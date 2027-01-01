//! `HirFunctionKind` — what a function is at its call and declaration site.
//!
//! Exit invariant: the class and receiver of a method live on the kind, so no
//! reader recovers them from a function's name or parameter list.

use crate::ids::{ParamId, TypeId};

/// What a `HirFunction` represents at the call and declaration site.
///
/// Codegen reads the owning class and the receiver parameter from here instead
/// of parsing the function name or scanning the parameter list. `Free` is the
/// dominant case.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum HirFunctionKind {
    /// Top-level free function. No enclosing class, no implicit `self`.
    #[default]
    Free,
    /// Class method — `class.method(args)` lowering. `class` is the
    /// owning type id; `self_param` is the `ParamId` of the implicit
    /// `self` (always param 0 in current sema, but the field is
    /// authoritative — codegen reads it instead of guessing).
    Method { class: TypeId, self_param: ParamId },
    /// Class **static** method — declared `static fn …` inside a
    /// class body. Lives in the class namespace (resolved through
    /// `ClassName.method(args)`) but takes no implicit `self`: the
    /// receiver is **not** synthesised at the call site, and the
    /// FFI signature has no extra leading `ptr` parameter. The
    /// owning `class` stays so existing helpers
    /// (`HirFunctionKind::class()`, method-table lookup, codegen
    /// dispatch) can still group static methods with their class.
    StaticMethod { class: TypeId },
    /// Class constructor — emits `_new(args) -> heap-owned class`.
    Constructor { class: TypeId, self_param: ParamId },
    /// Class destructor — runs at refcount → 0.
    Destructor { class: TypeId, self_param: ParamId },
}

impl HirFunctionKind {
    /// `Some(class)` when the function lives inside a class
    /// (Method / StaticMethod / Constructor / Destructor); `None`
    /// for a free fn.
    pub fn class(self) -> Option<TypeId> {
        match self {
            HirFunctionKind::Free => None,
            HirFunctionKind::Method { class, .. }
            | HirFunctionKind::StaticMethod { class }
            | HirFunctionKind::Constructor { class, .. }
            | HirFunctionKind::Destructor { class, .. } => Some(class),
        }
    }

    /// `Some(class)` when the function is that class's destructor.
    pub fn destructor_class(self) -> Option<TypeId> {
        match self {
            HirFunctionKind::Destructor { class, .. } => Some(class),
            HirFunctionKind::Free
            | HirFunctionKind::Method { .. }
            | HirFunctionKind::StaticMethod { .. }
            | HirFunctionKind::Constructor { .. } => None,
        }
    }

    /// Whether the program runs such a function where no call of it is written: `new` runs a
    /// constructor, and a release runs a destructor.
    pub fn runs_without_a_call(self) -> bool {
        match self {
            HirFunctionKind::Constructor { .. } | HirFunctionKind::Destructor { .. } => true,
            HirFunctionKind::Free
            | HirFunctionKind::Method { .. }
            | HirFunctionKind::StaticMethod { .. } => false,
        }
    }

    /// `Some(self_param)` for instance methods / ctors / dtors;
    /// `None` for free fns **and** for static methods (no
    /// implicit receiver).
    pub fn self_param(self) -> Option<ParamId> {
        match self {
            HirFunctionKind::Free | HirFunctionKind::StaticMethod { .. } => None,
            HirFunctionKind::Method { self_param, .. }
            | HirFunctionKind::Constructor { self_param, .. }
            | HirFunctionKind::Destructor { self_param, .. } => Some(self_param),
        }
    }

    /// `true` if this kind is specifically a `static fn` declared
    /// inside a class body — i.e. a class-scoped function that
    /// takes no implicit `self`. Method-call dispatch in sema
    /// reads this to decide whether to synthesise a receiver
    /// before emitting the call.
    ///
    /// Distinct from "has no `self_param`" because [`Free`] also
    /// has no self but isn't a class method — stdlib free-fn
    /// synthesis (`native_fn::synthesise_native_fn`, `free_function::synthesize`)
    /// keeps `Free` for class methods whose kind metadata is not
    /// preserved through serialization, and those still need the
    /// receiver injected at the call site.
    pub fn is_static_method(self) -> bool {
        matches!(self, HirFunctionKind::StaticMethod { .. })
    }
}
