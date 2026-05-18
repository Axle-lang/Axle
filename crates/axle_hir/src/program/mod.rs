//! `HirProgram` — the top-level HIR container.
//!
//! Each HIR item is addressed by a typed id so the tree stays flat
//! and cross-references stay `Copy`. The types here hold every kind
//! of declaration Axle supports; AST→HIR construction is a separate
//! phase in `axle_sema`.
//!
//! The container itself + every `impl HirProgram` method live in
//! this file. Sub-shapes — parameter / local bindings, function /
//! lambda shapes, type definitions — live in sibling modules and are
//! re-exported here so the historical
//! `use axle_hir::program::HirFunction` paths keep working.

mod binding;
mod function;
#[cfg(debug_assertions)]
mod invariants;
mod queries;
mod type_def;

pub use binding::{HirLocal, HirParameter, ParamAbiAttrs, SlotClass};
pub use function::{FpMode, HirFunction, HirFunctionKind, HirLambda, InlineHint};
pub use type_def::{HirEnumVariant, HirField, HirGlobal, HirInterfaceMethod, HirTypeDef};

use crate::analysis::{
    AliasingMap, DevirtCandidate, LoopShapeInfo, ParamEscapeMask, ParamMutationMask, PurityInfo,
    TerminationInfo,
};
use crate::ids::{FunctionId, HirNodeId, LambdaId, StringId, TypeId};

/// Top-level HIR container. Every item is addressed by id;
/// references are Copy-cheap indices.
#[derive(Debug, Clone, Default)]
pub struct HirProgram {
    /// Top-level user functions plus stdlib synthesis.
    /// **Invariant**: `functions[fid.0 as usize].id == fid` for
    /// every entry. External callers must use [`Self::push_function`]
    /// to maintain it; pushing onto the field directly would shift
    /// the id↔slot mapping `axle_codegen::ProgramCodegen` relies on.
    pub functions: Vec<HirFunction>,
    /// User-defined types (struct / class / interface / enum /
    /// alias). **Invariant**: each entry's `TypeId` matches its
    /// position in the vec. Use [`Self::add_type`] (or its
    /// historical alias [`Self::push_type`]) to append; the
    /// public field stays accessible for read-side iteration but
    /// mutating it skips the invariant guard.
    ///
    /// V-04: kept `pub` for the dozens of read-side iterations
    /// that scan `.types` directly (LSP, codegen, pretty-print,
    /// assignability). Writes are now routed exclusively through
    /// [`Self::add_type`] and [`Self::types_def_mut`] — the only
    /// in-place mutation site is `stdlib_class::register_class`
    /// which patches a method list onto an already-registered
    /// class definition. External code that pushes into `.types`
    /// directly silently breaks the `id == index` invariant.
    pub types: Vec<(TypeId, HirTypeDef)>,
    pub lambdas: Vec<HirLambda>,
    /// Top-level `let` / `const` bindings, addressed by [`crate::GlobalId`].
    pub globals: Vec<HirGlobal>,
    /// Interned string literals addressed by `StringId`.
    pub strings: Vec<String>,
    /// Reverse index `string bytes → StringId`, kept in lockstep
    /// with `strings` by `intern_string`. O(1) deduplication.
    /// Never serialised — "re-derive from `strings` after
    /// deserialization" is trivial.
    string_index: std::collections::HashMap<String, StringId>,
    /// TypeIds whose LLVM representation is a 32-bit handle (not
    /// a heap struct). Populated by `axle_sema::stdlib_class` when
    /// it synthesises stdlib classes from metadata — the native FFI
    /// side treats each class instance as an `i32` registry index
    /// (`__axle_stdlib_xxx_Foo_new` returns one, `_get/_set/...`
    /// consume one), so the Axle side follows suit.
    ///
    /// V-05: kept `pub` for the read-side `.contains(&ty)` queries
    /// (`axle_codegen::ProgramCodegen::is_stdlib_handle_class`,
    /// `transforms::escape::promoter`). Writes are now funnelled
    /// through [`Self::add_stdlib_handle_class`] so external code
    /// can't accidentally smuggle a non-handle TypeId into the
    /// set and break the i32-vs-pointer ABI.
    pub stdlib_handle_classes: std::collections::HashSet<TypeId>,
    /// Next available `HirNodeId` value. Sema's `LowerCtx` mints ids
    /// during AST→HIR conversion; this field is the high-water mark
    /// after lowering finishes, available to Phase 2 passes that
    /// need to mint additional nodes (e.g. `inline_trivial` cloning
    /// trivial-fn bodies into call sites — see `alloc_node_id`).
    pub next_node_id: u32,
    /// Functions whose body **may** propagate an exception to the
    /// caller — either through a direct `throw` statement, a `throws T`
    /// declaration, or a transitive call to another function in this
    /// set. Populated by `axle_sema::hir_builder::may_throw::compute`
    /// after the structural passes run.
    ///
    /// Codegen's polling-model post-call check
    /// (`emit_post_call_unwind_check`) consults this set to skip the
    /// `axle_has_exception` check on calls whose callee is proven
    /// non-throwing. Functions absent from the set never throw under
    /// any reachable execution.
    ///
    /// Conservatism: native / extern / unresolved targets are treated
    /// as members of this set (they may throw arbitrarily), so an
    /// empty set just means "no analysis ran" — the codegen still
    /// instruments every call.
    pub may_throw: std::collections::HashSet<FunctionId>,

    // Placeholders populated by the analyses. Today every map is
    // empty and codegen ignores them. Defined ahead of time so call
    // sites don't churn when the analyses light up.
    /// Per-function memory-effect / purity summary.
    /// Drives `memory(...)`, `nofree`, `nosync` LLVM attributes.
    pub purity: std::collections::HashMap<FunctionId, PurityInfo>,

    /// Per-function termination summary. Drives `willreturn` /
    /// `mustprogress`.
    pub termination: std::collections::HashMap<FunctionId, TerminationInfo>,

    /// Pointer-equivalence classes for scoped `!noalias`.
    pub aliasing: AliasingMap,

    /// Per-function bitmask of "this parameter doesn't escape".
    /// Drives `nocapture`.
    pub escape_params: std::collections::HashMap<FunctionId, ParamEscapeMask>,

    /// Per-function read/write bitmask per parameter. Drives
    /// `readonly` / `writeonly` per-param attributes.
    pub param_mutation: std::collections::HashMap<FunctionId, ParamMutationMask>,

    /// Devirtualisation candidates per call site. Drives `!callees`
    /// metadata + direct-call rewrites.
    pub devirtualize: std::collections::HashMap<HirNodeId, Vec<DevirtCandidate>>,

    /// Loop shape hints per loop site. Drives unroll / vectorize /
    /// `!llvm.loop.parallel_accesses`.
    pub loop_shape: std::collections::HashMap<HirNodeId, LoopShapeInfo>,

    /// Bounds-check sites that the eliminator proved redundant —
    /// codegen consults this set before emitting the runtime length
    /// guard.
    pub elided_bounds_checks: std::collections::HashSet<HirNodeId>,

    /// Null-check sites that the eliminator proved redundant —
    /// codegen consults this before emitting the runtime
    /// `axle_null_check`.
    pub elided_null_checks: std::collections::HashSet<HirNodeId>,

    /// `HirNodeId`s of `Call` expressions in tail position.
    /// Codegen consults this set after `build_call` and stamps the
    /// LLVM `tail` qualifier on the call site. Sema's
    /// `analysis::tail_call::compute` is the sole writer.
    pub tail_call_sites: std::collections::HashSet<HirNodeId>,
}

impl HirProgram {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a function and return its [`FunctionId`].
    pub fn push_function(&mut self, mut f: HirFunction) -> FunctionId {
        let id = FunctionId::new(self.functions.len() as u32);
        f.id = id;
        self.functions.push(f);
        id
    }

    /// Iterate user-defined (non-native) functions by shared borrow.
    /// Every sema analysis/check that skips `is_native` fns can drop
    /// its `for f in &program.functions { if f.is_native { continue } }`
    /// boilerplate and use this filter directly.
    pub fn iter_user_functions(&self) -> impl Iterator<Item = &HirFunction> {
        self.functions.iter().filter(|f| !f.is_native)
    }

    /// Mutable counterpart of [`Self::iter_user_functions`] — same
    /// `is_native` skip semantics.
    pub fn iter_user_functions_mut(&mut self) -> impl Iterator<Item = &mut HirFunction> {
        self.functions.iter_mut().filter(|f| !f.is_native)
    }

    /// Overwrite the function at `id` with `hf`, preserving the id.
    /// Used by the `hir_builder::LowerDeclarationsVisitor` to fill in the body
    /// of a function whose slot was pre-reserved by
    /// `RegisterVisitor`. Panics on out-of-range indices — ids are
    /// always obtained from a prior `push_function`, so that's a
    /// programming error.
    pub fn set_function(&mut self, id: FunctionId, mut hf: HirFunction) {
        hf.id = id;
        self.functions[id.0 as usize] = hf;
    }

    /// Add a type definition and return its [`TypeId`].
    pub fn push_type(&mut self, def: HirTypeDef) -> TypeId {
        let id = TypeId::new(self.types.len() as u32);
        self.types.push((id, def));
        id
    }

    /// Add a type definition and return its [`TypeId`]. V-04 alias
    /// for [`Self::push_type`] — the API surface uses `add_*` for
    /// invariant-maintaining mutators and `push_*` for the historical
    /// names that pre-existing call sites still use.
    pub fn add_type(&mut self, def: HirTypeDef) -> TypeId {
        self.push_type(def)
    }

    /// In-place mutator for an already-registered type definition.
    /// V-04 escape hatch: `axle_sema::stdlib_class::register_class`
    /// allocates a class TypeId before knowing its method list, then
    /// patches the methods in once they're synthesised. Returns
    /// `None` for an out-of-range id so the caller can produce a
    /// diagnostic rather than panic.
    pub fn types_def_mut(&mut self, id: TypeId) -> Option<&mut HirTypeDef> {
        self.types.get_mut(id.0 as usize).map(|(_, d)| d)
    }

    /// Mark `id` as a stdlib-handle class. V-05 invariant guard:
    /// only `axle_sema::stdlib_class` should call this — every
    /// codegen path that decides between i32-handle ABI and heap
    /// pointer ABI consults [`Self::stdlib_handle_classes`] as
    /// the source of truth.
    pub fn add_stdlib_handle_class(&mut self, id: TypeId) {
        self.stdlib_handle_classes.insert(id);
    }

    /// Add a lambda body and return its [`LambdaId`].
    pub fn push_lambda(&mut self, mut l: HirLambda) -> LambdaId {
        let id = LambdaId::new(self.lambdas.len() as u32);
        l.id = id;
        self.lambdas.push(l);
        id
    }

    /// Intern a string literal and return its [`StringId`]. If the
    /// same bytes were already interned, return the existing id —
    /// O(1) amortised via `string_index`.
    pub fn intern_string(&mut self, s: String) -> StringId {
        if let Some(&id) = self.string_index.get(&s) {
            return id;
        }
        let id = StringId::new(self.strings.len() as u32);
        self.string_index.insert(s.clone(), id);
        self.strings.push(s);
        id
    }

    // Read-side accessors (function, type_def, lambda, string,
    // may_throw_for, alloc_node_id, class_base, method_fn_id) live
    // in [`queries`]. Debug-only invariants (assert_well_formed,
    // validate_references) live in [`invariants`].
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stmt::HirBlock;
    use crate::ty::HirType;
    use axle_diagnostics::Span;

    #[test]
    fn empty_program_construction() {
        let p = HirProgram::new();
        assert!(p.functions.is_empty());
        assert!(p.types.is_empty());
        assert!(p.lambdas.is_empty());
    }

    #[test]
    fn push_function_assigns_id() {
        let mut p = HirProgram::new();
        let f = HirFunction {
            id: FunctionId::new(999), // will be overwritten
            name: "main".into(),
            kind: HirFunctionKind::Free,
            params: Vec::new(),
            return_type: HirType::Unit,
            body: HirBlock::empty(Span::dummy()),
            throws: Vec::new(),
            is_async: false,
            is_native: false,
            locals: Vec::new(),
            span: Span::dummy(),
            fp_mode: FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,
            inline_hint: InlineHint::None,
        };
        let id = p.push_function(f);
        assert_eq!(id, FunctionId::new(0));
        assert_eq!(p.function(id).name, "main");
    }

    #[test]
    fn intern_string_dedupes() {
        let mut p = HirProgram::new();
        let a = p.intern_string("hello".into());
        let b = p.intern_string("hello".into());
        let c = p.intern_string("world".into());
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(p.string(a), "hello");
        assert_eq!(p.string(c), "world");
    }

    #[test]
    fn push_type_assigns_id() {
        let mut p = HirProgram::new();
        let id = p.push_type(HirTypeDef::Alias {
            name: "Int".into(),
            target: HirType::I32,
        });
        assert_eq!(id, TypeId::new(0));
        assert!(matches!(p.type_def(id), HirTypeDef::Alias { .. }));
    }
}
