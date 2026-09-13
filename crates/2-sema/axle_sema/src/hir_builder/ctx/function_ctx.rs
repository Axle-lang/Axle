//! Per-function state extracted from [`LowerCtx`].
//!
//! [`LowerCtx`] keeps per-program state (the `HirProgram` under
//! construction, the error sink, the naming cache) separate from the
//! per-function state held here: the lexical scope, the locals
//! buffer, the current class / self / bounds / null narrowing, and
//! the per-function id counters.
//!
//! Grouping the per-fn state into [`FunctionCtx`] makes a snapshot a
//! `mem::replace(self, FunctionCtx::fresh())`, so any new per-fn field
//! is captured automatically. This structurally prevents nested
//! functions from leaking per-fn state (e.g. `bounds_scope`,
//! `null_scope`) into their parent.

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_common::id_alloc::IdAllocator;
use axle_hir::{HirLocal, HirType, LocalId, ParamId, TypeId};

use crate::hir_builder::bounds::BoundsScope;
use crate::hir_builder::null_scope::NullScope;
use crate::hir_builder::scope::ScopeEnv;
use crate::hir_builder::type_scope::TypeScope;

/// Per-function lowering state. Reset by `LowerCtx::begin_function`
/// at the entry of every function body; snapshotted en bloc by
/// `LowerCtx::save_function_state` when a nested function is about
/// to be lowered.
pub(crate) struct FunctionCtx {
    /// Lexical scope for name resolution (Identifier → Local/Param).
    pub(crate) scope: ScopeEnv,
    /// Locals introduced by the function currently being converted.
    /// Drained and attached to the resulting `HirFunction` at the
    /// end of function assembly.
    pub(crate) current_locals: Vec<HirLocal>,
    /// `Some(class_id)` while lowering the body of a class method,
    /// else `None`. Used by `identifier::check` to resolve a bare
    /// name (`closed`) as an implicit `self.closed` when the current
    /// class has a field of that name.
    pub(crate) current_class: Option<TypeId>,
    /// `ParamId` of the implicit `self` parameter injected by
    /// `function::convert_method`. Used by `access::self_field_ref`
    /// so the `self` receiver is never hardcoded as `ParamId(0)`.
    pub(crate) current_self_param: Option<ParamId>,
    /// `Some(class_id)` only while lowering a **constructor** body — lets
    /// `lvalue::convert` permit `readonly`-field writes on `self` in the
    /// ctor and reject them everywhere else.
    pub(crate) current_ctor_class: Option<TypeId>,
    /// `Some((param, ty))` while lowering a trait `impl Self` body whose
    /// receiver is a **value type** (a primitive like `i32`, which has no
    /// class `TypeId`). `self_expr` resolves `self` to a by-value `Param`
    /// read of `ty` rather than the object-pointer `SelfExpr` node — the only
    /// `self` shape codegen can emit for a non-object receiver. Mutually
    /// exclusive with `current_class` (a class receiver keeps the normal
    /// object `self`).
    pub(crate) current_value_self: Option<(ParamId, HirType)>,
    /// Compile-time integer-range table for the current function.
    pub(crate) bounds_scope: BoundsScope,
    /// Null-narrowing table for the current function.
    pub(crate) null_scope: NullScope,
    /// `is`-narrowing (smart-cast) table for the current function: the
    /// subclass each `Local` / `Param` has been proven to be in scope.
    pub(crate) type_scope: TypeScope,
    /// Per-function `LocalId` counter. Starts at 0 for every function
    /// (reset en bloc by `begin_function` via `FunctionCtx::fresh`); the
    /// `ParamId(0)`/`LocalId(0)` convention is load-bearing on the codegen
    /// side (`bind_parameters` indexes `cg.params` by raw `ParamId.0`,
    /// `self_expr` hardcodes `Param(0)` as the implicit `self`).
    pub(in crate::hir_builder) next_local_id: IdAllocator<LocalId>,
    /// Per-function `ParamId` counter.
    pub(in crate::hir_builder) next_param_id: IdAllocator<ParamId>,
    /// The expected function signature for the **next** lambda expression
    /// lowered, set by a call/`let` site right before it converts a lambda
    /// argument or initialiser. `lambda::check` `take()`s it to type an
    /// untyped lambda parameter (`(a, b) => …`) from its context. `None`
    /// outside that narrow window.
    pub(crate) expected_lambda_sig: Option<axle_hir::FunctionSig>,
    /// Declared return type of the function currently being lowered, pinned
    /// by `HirFunctionBuilder::build` around the body walk. `None` outside a
    /// body (or for the rare builder path that doesn't set it). Read by
    /// `stmt::return_stmt` to box a primitive `return` value flowing into a
    /// trait-typed return slot (primitive→trait coercion, §5.11.5).
    pub(crate) current_return_type: Option<HirType>,
    /// Lexical nesting depth of `unsafe { … }` blocks in the function
    /// currently being lowered. `> 0` means raw-pointer operations
    /// (deref of `ptr<T>`, `i64 ↔ ptr` casts) are permitted; at `0`
    /// they are rejected with E0707. Per-function so a nested `fn`
    /// declared inside an `unsafe` block does not inherit the marker
    /// — each function declares its own `unsafe` regions.
    pub(crate) unsafe_depth: u32,
    /// Compile-time `bool` value of each `const` boolean local in the
    /// function. Populated by `var_decl` for an immutable `const b = true`
    /// binding (a `let` is `Mutable` and could be reassigned, so it is not
    /// recorded). Read by bool-`match` exhaustiveness so a `match b { YES =>
    /// …, NO => … }` over `const` boolean patterns is proven to cover both
    /// `true` and `false` rather than being reported non-exhaustive.
    pub(crate) const_bool_locals: HashMap<LocalId, bool>,
    /// Every name the body being lowered re-binds as a whole (`a = …`),
    /// collected off the AST by `rebound::rebound_names` before the walk
    /// starts. Read by `var_decl::promote_array_size`, which decides a local's
    /// slot shape at its declaration and so cannot wait for the body: an
    /// inline array slot is only sound while the binding is never rewritten.
    /// See `hir_builder::rebound` for which way the conservative answer runs.
    pub(crate) rebound_names: HashSet<String>,
    /// Lexical nesting depth of lambda bodies currently being lowered.
    /// `> 0` at the entry of a lambda's `check` means it sits inside
    /// another lambda — a nested capturing closure, rejected in Stage 1
    /// with E0700. Per-function (reset by [`Self::fresh`]).
    pub(crate) lambda_depth: u32,
}

impl FunctionCtx {
    /// Fresh per-fn state — a blank slate for a new function body.
    pub(crate) fn fresh() -> Self {
        Self {
            scope: ScopeEnv::new(),
            current_locals: Vec::new(),
            current_class: None,
            current_self_param: None,
            current_ctor_class: None,
            current_value_self: None,
            bounds_scope: BoundsScope::new(),
            null_scope: NullScope::new(),
            type_scope: TypeScope::new(),
            current_return_type: None,
            next_local_id: IdAllocator::new(0),
            next_param_id: IdAllocator::new(0),
            expected_lambda_sig: None,
            rebound_names: HashSet::new(),
            unsafe_depth: 0,
            const_bool_locals: HashMap::new(),
            lambda_depth: 0,
        }
    }

    /// Replace `*self` with [`Self::fresh`], returning the old state
    /// so the caller can restore it later. The atomic en-bloc swap
    /// is the whole point of this struct: any new per-fn field is
    /// snapshotted automatically without having to update
    /// `save_function_state` by hand.
    pub(crate) fn snapshot(&mut self) -> FunctionCtx {
        mem::take(self)
    }

    /// Restore a previously-captured snapshot.
    pub(crate) fn restore(&mut self, snap: FunctionCtx) {
        *self = snap;
    }
}

impl Default for FunctionCtx {
    fn default() -> Self {
        Self::fresh()
    }
}
