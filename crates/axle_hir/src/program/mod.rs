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

mod alloc_strategy;
mod binding;
mod function;
#[cfg(debug_assertions)]
mod invariants;
mod queries;
mod type_def;

pub use alloc_strategy::{HirAllocStrategy, MallocRuntimeCheck};
pub use binding::{HirLocal, HirParameter, ParamAbiAttrs, SlotClass};
pub use function::{FpMode, HirFunction, HirFunctionKind, HirLambda, InlineHint};
pub use queries::NodeIdAllocator;
pub use type_def::{
    HirConstValue, HirEnumVariant, HirField, HirGlobal, HirInterfaceMethod, HirTypeDef,
};

use crate::analysis::{
    AliasingMap, LoopShapeInfo, ParamEscapeMask, ParamMutationMask, PurityInfo, TerminationInfo,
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
    /// Kept `pub` for the dozens of read-side iterations that scan
    /// `.types` directly (LSP, codegen, pretty-print, assignability).
    /// Writes route exclusively through [`Self::add_type`] and
    /// [`Self::types_def_mut`] — the only in-place mutation site is
    /// `stdlib_class::register_class`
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
    /// Kept `pub` for the read-side `.contains(&ty)` queries
    /// (`axle_codegen::ProgramCodegen::is_stdlib_handle_class`,
    /// `transforms::escape::promoter`). Writes funnel through
    /// [`Self::add_stdlib_handle_class`] so external code
    /// can't accidentally smuggle a non-handle TypeId into the
    /// set and break the i32-vs-pointer ABI.
    pub stdlib_handle_classes: std::collections::HashSet<TypeId>,
    /// TypeIds of stdlib-synthesised classes in the `Throwable`
    /// hierarchy. A separate marker is needed because synthesised
    /// stdlib classes carry `base: None` (their parent's fields are
    /// flattened into the child's layout), so the chain walker can't
    /// distinguish them from a user-declared bare class that happens
    /// to share a name. Populated by
    /// `axle_sema::stdlib_class::synthesize`; consumed by
    /// [`Self::class_is_throwable`].
    pub stdlib_exception_classes: std::collections::HashSet<TypeId>,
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

    /// Loop shape hints per loop site. Drives unroll / vectorize /
    /// `!llvm.loop.parallel_accesses`.
    pub loop_shape: std::collections::HashMap<HirNodeId, LoopShapeInfo>,

    /// `HirNodeId`s of `Call` expressions in tail position.
    /// Codegen consults this set after `build_call` and stamps the
    /// LLVM `tail` qualifier on the call site. Sema's
    /// `analysis::tail_call::compute` is the sole writer.
    pub tail_call_sites: std::collections::HashSet<HirNodeId>,

    /// Per `Call` expression (`HirNodeId`), the owned-local scope-exit
    /// cleanups that were active at that call point, in LIFO drop order.
    /// When a callee throws and the exception propagates out of the
    /// frame with **no enclosing try-scope**, codegen's synthesized
    /// post-call unwind edge re-emits these — the normal-exit edge runs
    /// them as ordinary HIR statements, but the unwind edge bypasses the
    /// statement list, so without this it would leak every owned local
    /// (`Shared<T>` dec, `T[]` free, `DropOwnedObject`, `StackDtor`, …).
    /// Sema's `hir_passes::drop_insertion` is the sole writer; it stamps
    /// every call (the may-throw filter is codegen's existing
    /// `skip_check`, so a non-throwing call's entry is simply never read).
    pub call_site_unwind_cleanups: std::collections::HashMap<HirNodeId, Vec<crate::stmt::HirStmt>>,

    /// For each class `TypeId`, the list of every class whose `base`
    /// chain reaches it (transitively), starting with the parent
    /// itself. Codegen's exception dispatch reads `subclass_closure[Expected]`
    /// instead of recomputing the transitive closure per catch arm.
    /// Sema's `analysis::subclass_closure::run` is the sole writer.
    pub subclass_closure: std::collections::HashMap<TypeId, Vec<TypeId>>,

    /// For each class `TypeId`, whether a fresh allocation of it needs
    /// a pre-ctor `memset(self, 0)`. `true` (the conservative value,
    /// also returned for any absent key) when the type has no
    /// registered ctor or its ctor does not provably initialise every
    /// field (`!ctor_inits_all`); `false` when the ctor writes every
    /// field on the straight-line path. Codegen's `alloc/heap.rs`
    /// reads this by `TypeId` at every `new T(args)` site — both the
    /// `*Alloc` HIR nodes and the bare-`Foo(args)` constructor-call
    /// path — instead of re-combining the `constructors` index with
    /// `ctor_inits_all`. Sema's `analysis::zero_init::run` is the sole
    /// writer; it must run after `ctor_init` (it reads `ctor_inits_all`).
    pub requires_zero_init: std::collections::HashMap<TypeId, bool>,

    /// `true` when at least one `HirCallTarget::VectorBuiltin` exists
    /// in the program — i.e. the user code actually invokes a SIMD
    /// op via the surface syntax (`f32x8.splat(...)` etc.).
    ///
    /// Codegen's `main_prologue::emit_simd_init` consults this flag
    /// and skips the `__axle_simd_init` call entirely for programs
    /// that never touch SIMD. The skip saves ~80 cycles of `cpuid` +
    /// 16 atomic stores at process startup — small absolute, but the
    /// entire population of non-SIMD binaries pays it without the gate.
    ///
    /// Set by sema's `vector_builtins::make_vec_call` (each call-site
    /// flips the flag once); never reset.
    pub uses_simd: bool,

    /// Set by sema whenever a `hash_key` builtin call is emitted (free
    /// function or method dispatch). Codegen's
    /// `builtins::emit_hash_seed_init` consults this flag and skips
    /// the `__axle_stdlib_random_nextI64` prologue + global write for
    /// programs that never hash. Saves one runtime FFI hop and the
    /// `@axle_hash_seed` global at startup on the (large) population
    /// of binaries that never touch a `HashMap` / `HashSet` /
    /// `__hash_key` call.
    pub uses_hash_key: bool,

    /// Set by sema whenever a `throw` statement or a `try` / `catch`
    /// block is built. Codegen's `main_prologue::emit_class_registry`
    /// consults this flag and skips the per-throwable-class
    /// `axle_register_exception_class` call sequence for programs
    /// with no user-level exception handling. An uncaught native
    /// throw still aborts cleanly via `axle_unhandled_exception` —
    /// the registry is only consulted by `axle_native_throw` when a
    /// catch site needs the class id, and without any `catch` block
    /// the registration is dead weight.
    pub uses_exceptions: bool,

    /// Strict error-model toggle (set in `pipeline::orchestrate`, read
    /// by `exception_check`). When `true`, EVERY thrown / propagated
    /// exception — any family — must be declared in the enclosing `!`
    /// set or caught, else E0005 (no unchecked exemption). On for user
    /// code, off for the stdlib (lenient: only checked families).
    pub strict_error_model: bool,

    /// Per-analysis "has-run" flags. `assert_well_formed` consults
    /// this in debug builds to flag a HirProgram reaching codegen
    /// without every required sema analysis having executed —
    /// without the bitmask we could not catch the case (every
    /// stamped enum has a valid default that doubles as a sentinel,
    /// so a missing analysis silently lets codegen consume the
    /// conservative-but-wrong default).
    pub analyses_run: AnalysesRun,
}

/// One bit per sema analysis. Defaults to `none` ; each analysis's
/// `run` / `compute` entry point flips its bit. The bitmask is
/// expanded as new analyses land — adding a new analysis means
/// adding its bit AND its flip in the `run` site AND a check in
/// [`HirProgram::assert_analyses_ran`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct AnalysesRun {
    pub may_throw: bool,
    pub tail_call: bool,
    pub call_effects: bool,
    pub purity: bool,
    pub termination: bool,
    pub arena_usage: bool,
    pub returns_owned_string: bool,
    pub ffi_string_ownership: bool,
    pub ctor_init: bool,
    pub zero_init: bool,
    pub loop_shape: bool,
    pub alloc_routing: bool,
    pub loop_arena_scope: bool,
    pub loop_unroll: bool,
    pub index_signedness: bool,
    pub main_signature: bool,
    pub tail_expr: bool,
    pub param_abi_attrs: bool,
    pub load_abi_attrs: bool,
    pub inline_decision: bool,
    pub subclass_closure: bool,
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

    /// Add a type definition and return its [`TypeId`]. Alias for
    /// [`Self::push_type`] — the API surface uses `add_*` for
    /// invariant-maintaining mutators and `push_*` for the alias
    /// names that existing call sites use.
    pub fn add_type(&mut self, def: HirTypeDef) -> TypeId {
        self.push_type(def)
    }

    /// In-place mutator for an already-registered type definition.
    /// Escape hatch for `axle_sema::stdlib_class::register_class`,
    /// which allocates a class TypeId before knowing its method list,
    /// then patches the methods in once they're synthesised. Returns
    /// `None` for an out-of-range id so the caller can produce a
    /// diagnostic rather than panic.
    pub fn types_def_mut(&mut self, id: TypeId) -> Option<&mut HirTypeDef> {
        self.types.get_mut(id.0 as usize).map(|(_, d)| d)
    }

    /// Mark `id` as a stdlib-handle class. Invariant guard:
    /// only `axle_sema::stdlib_class` should call this — every
    /// codegen path that decides between i32-handle ABI and heap
    /// pointer ABI consults [`Self::stdlib_handle_classes`] as
    /// the source of truth.
    pub fn add_stdlib_handle_class(&mut self, id: TypeId) {
        self.stdlib_handle_classes.insert(id);
    }

    /// Mark `id` as a stdlib-synthesised throwable class.
    /// Only `axle_sema::stdlib_class::synthesize` should call this —
    /// see [`Self::stdlib_exception_classes`] for the rationale.
    pub fn add_stdlib_exception_class(&mut self, id: TypeId) {
        self.stdlib_exception_classes.insert(id);
    }

    /// Walk `id`'s `base` chain, most-derived first. Yields `id`,
    /// then its immediate parent, then its grandparent, … Stops at
    /// the first non-class or at `MAX_INHERITANCE_DEPTH` (guard
    /// against a malformed cyclic chain).
    pub fn base_chain(&self, id: TypeId) -> impl Iterator<Item = TypeId> + '_ {
        let mut cur = Some(id);
        let mut depth = 0;
        std::iter::from_fn(move || {
            let next = cur?;
            if depth > axle_common::limits::MAX_INHERITANCE_DEPTH {
                cur = None;
                return None;
            }
            depth += 1;
            // `class_base` resolves the parent via a bounds-checked
            // lookup, so a stray / unregistered `TypeId` ends the
            // chain instead of panicking.
            cur = self.class_base(next);
            Some(next)
        })
    }

    /// `true` iff `id` is a stdlib-synthesised throwable class or
    /// transitively extends one. User-declared classes are
    /// recognised iff their `extends` chain reaches a stdlib
    /// throwable root — a bare `class Foo {}` returns `false` even
    /// if its name shadows a stdlib exception.
    pub fn class_is_throwable(&self, id: TypeId) -> bool {
        self.base_chain(id)
            .any(|c| self.stdlib_exception_classes.contains(&c))
    }

    /// `true` iff `id`'s `base` chain reaches `ancestor`. Strict —
    /// `class_extends(id, id) == false`.
    pub fn class_extends(&self, id: TypeId, ancestor: TypeId) -> bool {
        self.base_chain(id).skip(1).any(|c| c == ancestor)
    }

    /// `true` iff `class_id` (or any of its base classes) implements
    /// `iface`, walking transitively through `interface … extends …`
    /// chains. A `class Pattern implements Closeable { … }` returns
    /// `true` for `iface = Closeable`; a `class Foo extends Pattern`
    /// also returns `true` (inherits the implementation).
    pub fn class_implements(&self, class_id: TypeId, iface: TypeId) -> bool {
        for cls in self.base_chain(class_id) {
            let HirTypeDef::Class { interfaces, .. } = self.type_def(cls) else {
                continue;
            };
            if interfaces
                .iter()
                .any(|&i| self.interface_chain_reaches(i, iface))
            {
                return true;
            }
        }
        false
    }

    /// `true` iff starting from interface `start` and walking
    /// `extends` reaches `target`. Reflexive (`start == target` →
    /// `true`). Depth-capped to keep a malformed cyclic interface
    /// graph from spinning forever.
    fn interface_chain_reaches(&self, start: TypeId, target: TypeId) -> bool {
        let mut stack = vec![start];
        let mut depth = 0;
        while let Some(i) = stack.pop() {
            if i == target {
                return true;
            }
            if depth > axle_common::limits::MAX_INHERITANCE_DEPTH {
                return false;
            }
            depth += 1;
            if let HirTypeDef::Interface { extends, .. } = self.type_def(i) {
                stack.extend_from_slice(extends);
            }
        }
        false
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
            body: HirBlock::empty(Span::dummy()),
            ..Default::default()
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
            span: Span::dummy(),
        });
        assert_eq!(id, TypeId::new(0));
        assert!(matches!(p.type_def(id), HirTypeDef::Alias { .. }));
    }
}
