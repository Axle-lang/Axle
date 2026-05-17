//! `HirFunction` / `HirProgram` — the top-level HIR container.
//!
//! Each HIR item is addressed by a typed id so the tree stays flat
//! and cross-references stay `Copy`. The types here hold every kind
//! of declaration Axle supports; AST→HIR construction is a separate
//! phase in `axle_sema`.

use crate::analysis::{
    AliasingMap, DevirtCandidate, LoopShapeInfo, ParamEscapeMask, ParamMutationMask, PurityInfo,
    TerminationInfo,
};
use crate::ids::{FunctionId, GlobalId, HirNodeId, LambdaId, LocalId, ParamId, StringId, TypeId};
use crate::stmt::HirBlock;
use crate::ty::HirType;
use axle_common::OwnershipKind;
use axle_diagnostics::Span;

/// Storage class for a parameter — picked by sema's
/// `slot_class_annotate` pass and consumed by codegen's
/// `bind_parameters`. `Direct` keeps the LLVM SSA value on the
/// register/argument; `Alloca` materialises an entry-block alloca
/// so the binding survives mutation or has its address taken.
///
/// Default is `Alloca` (conservative): a HIR built without the
/// annotate pass — ad-hoc test code, hand-rolled fixtures —
/// produces correct (if unoptimised) LLVM. Sema downgrades to
/// `Direct` only after proving the param is read-only and not
/// `&param`-taken.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum SlotClass {
    /// Read-only, non-address-taken — keep on the register.
    Direct,
    /// Mutated or `&`-taken — needs a real entry-block alloca.
    #[default]
    Alloca,
}

/// One parameter of a function — resolved name, type, ownership, id.
#[derive(Debug, Clone)]
pub struct HirParameter {
    pub id: ParamId,
    pub name: String,
    pub ty: HirType,
    pub ownership: OwnershipKind,
    pub span: Span,
    pub noalias: bool,
    /// Storage class decided by sema's `slot_class_annotate` pass.
    /// See [`SlotClass`].
    pub slot_class: SlotClass,
    /// LLVM-ABI parameter attribute summary, stamped by sema's
    /// `analysis::param_abi_attrs::run`. Codegen reads these
    /// fields and applies the matching `nonnull` / `noundef`
    /// LLVM param attributes without re-deriving the rule from
    /// the `HirType` — "codegen reads, sema decides".
    pub abi_attrs: ParamAbiAttrs,
}

/// LLVM-ABI parameter attribute summary. Sema computes the values
/// from the type + ownership rules and stamps them on every
/// `HirParameter`; codegen lowers the booleans directly to LLVM
/// attributes (`nonnull`, `noundef`, …).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ParamAbiAttrs {
    /// LLVM `nonnull` — the parameter's pointer value is
    /// guaranteed non-null at every call site. True for the
    /// owning / borrow pointer types (`HeapOwned`, `HeapShared`,
    /// `Borrow`, `ArenaRef`) that Axle rules out a null on.
    pub nonnull: bool,
    /// LLVM `noundef` — the parameter is always a fully
    /// initialised value (no `uninitialized` / `poison`).
    /// Axle's `let x : T = …` form requires an initialiser, so
    /// every parameter qualifies.
    pub noundef: bool,
}

/// One local binding introduced inside a function body.
#[derive(Debug, Clone)]
pub struct HirLocal {
    pub id: LocalId,
    pub name: String,
    pub ty: HirType,
    pub span: Span,
    /// Storage class decided by sema's `slot_class::run` pass. The
    /// pass downgrades locals from the default `Alloca` to `Direct`
    /// when their body has no `Assign` / `Compound` / `IncDec`
    /// targeting them and no `&local` operator anywhere in the
    /// function body. A `Direct` local holds the init's SSA value
    /// straight in `EmitState::locals` — codegen skips the
    /// `alloca`/`store`/`load` chain that mem2reg would have
    /// collapsed at `-O1+`, mirroring the existing
    /// `HirParameter::slot_class` behaviour for read-only params.
    pub slot_class: SlotClass,
}

/// Floating-point precision contract for a [`HirFunction`].
///
/// Maps directly to LLVM's fast-math flag bundle. `Contract` is the
/// default — it permits fused multiply-add (`fma`) without any of
/// the reassociation / nan / inf / signed-zero relaxations that
/// would change observable arithmetic for code that already
/// behaves well. `Strict` disables every relaxation; `Fast` enables
/// all of them.
///
/// Today every `HirFunction` carries `Contract` by default; the
/// `@fast` / `@strict` / `@nnan` / `@ninf` annotations parse-side
/// will drive `Fast` / `Strict` in a follow-up.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum FpMode {
    /// All relaxations off — every FP op behaves like clang `-O0`
    /// without `-ffast-math`. Safe for hash / crypto code.
    Strict,
    /// `contract` only — permits `fma` fusion but nothing else.
    /// Default for every Axle function.
    #[default]
    Contract,
    /// Full IEEE relaxations (`fast` = `nnan`/`ninf`/`nsz`/
    /// `arcp`/`contract`/`afn`/`reassoc`). Safe for code that
    /// doesn't care about NaNs / signed zeros / reassociation.
    Fast,
}

/// What a `HirFunction` represents at the call/declaration site.
///
/// This enum lets codegen avoid *parsing* the function name
/// (`Class::method` / `Class::__ctor`) to recover the containing class
/// — and avoids re-deriving `current_this` from the parameter list.
/// The `self_param` for methods, constructors, and destructors lives
/// directly on the kind.
///
/// `Free` is the dominant case (any top-level `fn` without an
/// enclosing class).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum HirFunctionKind {
    /// Top-level free function. No enclosing class, no implicit `self`.
    #[default]
    Free,
    /// Class method — `class.method(args)` lowering. `class` is the
    /// owning type id; `self_param` is the `ParamId` of the implicit
    /// `self` (always param 0 in current sema, but the field is
    /// authoritative — codegen reads it instead of guessing).
    Method { class: TypeId, self_param: ParamId },
    /// Class constructor — emits `_new(args) -> heap-owned class`.
    Constructor { class: TypeId, self_param: ParamId },
    /// Class destructor — runs at refcount → 0.
    Destructor { class: TypeId, self_param: ParamId },
}

impl HirFunctionKind {
    /// `Some(class)` when the function lives inside a class
    /// (Method / Constructor / Destructor); `None` for a free fn.
    pub fn class(self) -> Option<TypeId> {
        match self {
            HirFunctionKind::Free => None,
            HirFunctionKind::Method { class, .. }
            | HirFunctionKind::Constructor { class, .. }
            | HirFunctionKind::Destructor { class, .. } => Some(class),
        }
    }

    /// `Some(self_param)` for methods/ctors/dtors; `None` for free fns.
    pub fn self_param(self) -> Option<ParamId> {
        match self {
            HirFunctionKind::Free => None,
            HirFunctionKind::Method { self_param, .. }
            | HirFunctionKind::Constructor { self_param, .. }
            | HirFunctionKind::Destructor { self_param, .. } => Some(self_param),
        }
    }
}

/// A top-level function — name, signature, body, and the locals
/// table accumulated during HIR construction.
#[derive(Debug, Clone)]
pub struct HirFunction {
    pub id: FunctionId,
    pub name: String,
    /// Free / Method / Constructor / Destructor + class & self param.
    /// Replaces the former pattern of re-parsing the function name
    /// to recover the class context.
    pub kind: HirFunctionKind,
    pub params: Vec<HirParameter>,
    pub return_type: HirType,
    pub body: HirBlock,
    pub throws: Vec<HirType>,
    pub is_async: bool,
    pub is_native: bool,
    /// Locals introduced in the body, addressed by `LocalId`.
    pub locals: Vec<HirLocal>,
    pub span: Span,
    /// Floating-point precision contract.
    /// Defaults to [`FpMode::Contract`] when no annotation is
    /// present. Codegen reads this when emitting `build_float_*`
    /// to stamp the matching LLVM fast-math flag bundle on each
    /// instruction.
    pub fp_mode: FpMode,
    /// `true` when this function's body **may** propagate an
    /// exception to its caller — direct `throw`, `throws T`
    /// declaration, or transitive call to another may-throwing
    /// function. Populated by
    /// [`axle_sema::hir_builder::analysis::may_throw::compute`]
    /// alongside the program-wide [`HirProgram::may_throw`]
    /// HashSet (the two are kept in lockstep so a future
    /// migration off the HashSet can flip every reader without
    /// re-running the analysis).
    ///
    /// Defaults to `false` — a fresh `HirFunction` constructed
    /// before the analysis ran is conservatively non-throwing;
    /// any reader that depends on the analysis having run must
    /// gate on it via the `may_throw::compute` invocation in the
    /// HIR-builder pipeline.
    pub may_throw: bool,
    /// `true` when this function's body contains a reachable
    /// `HirExprKind::ArenaAlloc`. Computed by
    /// [`axle_sema::hir_builder::analysis::arena_usage::compute`]
    /// once `lower_declarations` and the post-check transforms have
    /// settled the HIR shape. Codegen consults the field at every
    /// return / throw / unwind to decide whether to emit the
    /// `axle_arena_reset` runtime call — without this, every exit
    /// path would re-walk the body, an O(N×k) waste replicated
    /// across the lowering of each fn.
    ///
    /// Defaults to `false` — a fresh `HirFunction` constructed
    /// before the analysis ran is conservatively arena-free; readers
    /// that depend on this must run the analysis first (the
    /// hir-builder pipeline does so by default).
    pub uses_arena: bool,
    /// `true` when every field of the owning class is unconditionally
    /// initialised at the top level of this constructor body. Only
    /// meaningful for `HirFunctionKind::Constructor`; left `false`
    /// for other kinds. Computed by
    /// [`axle_sema::hir_builder::analysis::ctor_init::run`].
    ///
    /// Codegen reads the flag at every `new T(args)` site to decide
    /// whether the pre-ctor `memset(self, 0)` can be skipped — saves
    /// a memset per heap allocation when the ctor is provably
    /// total. Conservative: only top-level `this.field = value`
    /// statements count (no `if cond { this.x = 1 }` paths). Class
    /// hierarchies (any `base` set) and zero-field structs always
    /// stay `false`.
    pub ctor_inits_all: bool,
    /// Materialised LLVM-side return type, after target / runtime
    /// promotions. Today the only promotion is `fn main() : void`
    /// → `i32 main()` so the C runtime sees a well-formed entry
    /// point; future targets (WASM, freestanding, …) may want
    /// different rules and they're easier to centralise on a
    /// single sema field than to thread through codegen call sites.
    ///
    /// Computed by
    /// [`axle_sema::hir_builder::analysis::main_signature::run`]
    /// once the function table is settled. Defaults to a clone of
    /// `return_type` (no promotion) — the analysis overrides the
    /// `main` slot when it runs.
    pub effective_return_type: HirType,
    /// LLVM inline hint stamped by sema's
    /// `analysis::inline_decision::run`. Codegen applies the
    /// matching attribute (`alwaysinline` / `inlinehint`) without
    /// re-inspecting the body.
    pub inline_hint: InlineHint,
}

/// Compiler hint to the LLVM inliner — set by sema, read by codegen.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum InlineHint {
    /// No hint — let LLVM's cost model decide.
    #[default]
    None,
    /// `alwaysinline` — body is a single trivial expression, must
    /// inline regardless of opt level (matches the legacy
    /// `is_trivial` check in `axle_codegen::optimization::inline_hint`).
    Always,
}

impl HirFunction {
    /// Iterator over parameters declared `mut<T>`. Used by the
    /// E0281-emitting walker that flags `mut<T>` params declared
    /// but never assigned in the body.
    pub fn mut_params(&self) -> impl Iterator<Item = &HirParameter> {
        self.params
            .iter()
            .filter(|p| p.ownership == axle_common::OwnershipKind::Mutable)
    }

    /// Stamp `effective_return_type` from the source return type +
    /// the C-runtime `void main() → i32 main()` promotion rule.
    ///
    /// Sema's pipeline runs this once on every function via
    /// `axle_sema::hir_builder::analysis::main_signature::run`;
    /// the helper is also exposed here on the HIR type so test
    /// fixtures that build `HirFunction` directly can apply the
    /// same rule without depending on sema — "codegen reads,
    /// sema decides": a single source of truth reachable from
    /// every layer that needs the answer.
    pub fn promote_main_signature(&mut self) {
        self.effective_return_type = if self.name == axle_common::abi::fn_name::MAIN
            && matches!(self.return_type, HirType::Unit)
        {
            HirType::I32
        } else {
            self.return_type.clone()
        };
    }
}

/// A lambda body, stored separately from the `HirExpr::Lambda(LambdaId)`
/// reference that introduces it.
#[derive(Debug, Clone)]
pub struct HirLambda {
    pub id: LambdaId,
    pub params: Vec<HirParameter>,
    pub return_type: HirType,
    pub body: HirBlock,
    pub is_async: bool,
    pub span: Span,
}

/// One field of a struct / class layout.
#[derive(Debug, Clone)]
pub struct HirField {
    pub name: String,
    pub ty: HirType,
    pub span: Span,
}

/// Definition of a user-defined type, addressed by [`TypeId`].
#[derive(Debug, Clone)]
pub enum HirTypeDef {
    Struct {
        name: String,
        fields: Vec<HirField>,
        /// Interfaces this struct implements.
        implements: Vec<TypeId>,
    },
    Class {
        name: String,
        is_abstract: bool,
        base: Option<TypeId>,
        interfaces: Vec<TypeId>,
        fields: Vec<HirField>,
        /// Method ids on this class (bodies live as top-level
        /// `HirFunction` entries after sema synthesis).
        ///
        /// For an **instantiation** (`type_args` non-empty), this
        /// vec **reuses the template's method ids**. The bodies
        /// live once; codegen specialises per-call-site using the
        /// receiver's `type_args` (stdlib: routes through FFI
        /// mangling; user code: monomorphises at LLVM emit time).
        methods: Vec<FunctionId>,
        /// Generic type parameter names declared on the class
        /// (`["T"]` for `class ArrayList<T>`, `["K", "V"]` for
        /// `class HashMap<K, V>`). Non-empty **only on templates**;
        /// instantiations have this empty (their `type_args` is
        /// the concrete substitution).
        ///
        /// Drives stdlib FFI generic mangling — codegen reads it
        /// to decide between `mangle_method` (non-generic) and
        /// `mangle_generic_method` (one symbol per mono dimension
        /// instantiation).
        type_params: Vec<String>,
        /// Concrete type arguments for an **instantiation** of a
        /// generic class (e.g. `[I32]` for `Box<i32>`). Always
        /// empty for templates and for non-generic classes.
        /// Indexed in the same order as the template's
        /// `type_params` — `type_args[i]` is the substitution for
        /// `TypeParam(i)`.
        type_args: Vec<HirType>,
        /// For an instantiation, points back to its template's
        /// `TypeId`. `None` for templates and non-generic classes.
        /// Used by codegen to recover the template's name (for FFI
        /// mangling) and method bodies (for specialisation).
        template_id: Option<TypeId>,
    },
    Interface {
        name: String,
        /// Method signatures the interface requires.
        methods: Vec<HirInterfaceMethod>,
        /// Parent interfaces (`interface X extends A, B { ... }`).
        /// Method inheritance is not yet propagated — sema records
        /// the parents for future try-resources / Closeable
        /// discovery and for cross-interface conformance checks.
        extends: Vec<TypeId>,
    },
    Enum {
        name: String,
        variants: Vec<HirEnumVariant>,
    },
    /// `type Alias = Existing` — resolves to another HirType.
    Alias { name: String, target: HirType },
}

/// One method signature on an `interface`.
#[derive(Debug, Clone)]
pub struct HirInterfaceMethod {
    pub name: String,
    pub params: Vec<HirParameter>,
    pub return_type: HirType,
    pub throws: Vec<HirType>,
    pub span: Span,
}

/// One variant of an `enum`.
#[derive(Debug, Clone)]
pub struct HirEnumVariant {
    pub name: String,
    pub fields: Vec<HirType>,
    pub span: Span,
}

/// A top-level `let` / `const` global variable declaration.
///
/// Addressed by [`GlobalId`], whose numeric value is the index into
/// [`HirProgram::globals`]. Stored separately from locals (which live
/// on each [`HirFunction`]) so codegen can materialise them as
/// module-level LLVM globals rather than function-scoped allocas.
#[derive(Debug, Clone)]
pub struct HirGlobal {
    pub id: GlobalId,
    pub name: String,
    pub ty: HirType,
    pub span: Span,
}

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
    /// Top-level `let` / `const` bindings, addressed by [`GlobalId`].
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

    /// Look up a function by id. Panics on out-of-range ids because
    /// ids are always minted from the program itself.
    pub fn function(&self, id: FunctionId) -> &HirFunction {
        &self.functions[id.0 as usize]
    }

    /// `true` when the function `id` is in the analyzer's `may_throw`
    /// set — i.e. its body can possibly propagate an exception to
    /// the caller. Codegen consults this at every call site to
    /// decide whether the post-call `axle_has_exception` polling
    /// check is needed (skipped for statically-pure callees).
    ///
    /// Wraps the underlying `HashSet<FunctionId>` so the
    /// representation can migrate to a per-function `bool` field on
    /// [`HirFunction`] later without touching the dozen-plus call
    /// sites that ask this question. Returns `false` when the
    /// analyzer has not run yet (empty set means "no analysis");
    /// see the field doc on [`HirProgram::may_throw`] for how that
    /// conservativeness composes with codegen's always-instrument
    /// fallback.
    pub fn may_throw_for(&self, id: FunctionId) -> bool {
        self.may_throw.contains(&id)
    }

    /// Look up a type definition by id.
    pub fn type_def(&self, id: TypeId) -> &HirTypeDef {
        &self.types[id.0 as usize].1
    }

    /// Look up a lambda body by id.
    pub fn lambda(&self, id: LambdaId) -> &HirLambda {
        &self.lambdas[id.0 as usize]
    }

    /// Look up an interned string by id.
    pub fn string(&self, id: StringId) -> &str {
        &self.strings[id.0 as usize]
    }

    /// Mint a fresh [`HirNodeId`] using the program's high-water
    /// mark. Used by Phase 2 passes that introduce new nodes after
    /// AST→HIR lowering — most notably `inline_trivial`, which
    /// re-allocates ids for cloned trivial-fn subtrees so the
    /// "globally unique node id" invariant holds across inlining.
    pub fn alloc_node_id(&mut self) -> crate::HirNodeId {
        let id = crate::HirNodeId::new(self.next_node_id);
        self.next_node_id += 1;
        id
    }

    /// Verify structural invariants in debug builds.
    ///
    /// Checks that all ID vectors are dense — i.e. `functions[i].id.0 == i`
    /// for every element. This catches off-by-one bugs in the HIR builder
    /// allocator early, before codegen emits wrong function references.
    ///
    /// Called at the end of `build_hir` (sema) and could be called at the
    /// entry of `compile_to_ir` (codegen) without runtime cost in release
    /// builds (`#[cfg(debug_assertions)]`).
    #[cfg(debug_assertions)]
    pub fn assert_well_formed(&self) {
        for (i, f) in self.functions.iter().enumerate() {
            assert_eq!(
                f.id.0 as usize, i,
                "FunctionId({}) at index {} — function IDs must be dense",
                f.id.0, i
            );
        }
        for (i, l) in self.lambdas.iter().enumerate() {
            assert_eq!(
                l.id.0 as usize, i,
                "LambdaId({}) at index {} — lambda IDs must be dense",
                l.id.0, i
            );
        }
        for (i, (type_id, _)) in self.types.iter().enumerate() {
            assert_eq!(
                type_id.0 as usize, i,
                "TypeId({}) at index {} — type IDs must be dense",
                type_id.0, i
            );
        }
        // Once sema emits any diagnostic it bails out before we get
        // here, so a clean `HirProgram` reaching this assert must
        // not carry any `HirType::Error` on a function signature,
        // local, field, or interface method — those would crash
        // codegen downstream. Catch the leak at sema time with a
        // pointer to the site instead.
        for f in &self.functions {
            assert_ty_no_error(&f.return_type, || {
                format!("function `{}` return type", f.name)
            });
            for p in &f.params {
                assert_ty_no_error(&p.ty, || {
                    format!("function `{}` param `{}`", f.name, p.name)
                });
            }
            for l in &f.locals {
                assert_ty_no_error(&l.ty, || {
                    format!("function `{}` local `{}`", f.name, l.name)
                });
            }
        }
        for (tid, def) in &self.types {
            match def {
                HirTypeDef::Struct { name, fields, .. }
                | HirTypeDef::Class { name, fields, .. } => {
                    for fld in fields {
                        assert_ty_no_error(&fld.ty, || {
                            format!("type `{}` (TypeId({})) field `{}`", name, tid.0, fld.name)
                        });
                    }
                }
                HirTypeDef::Interface { name, methods, .. } => {
                    for m in methods {
                        assert_ty_no_error(&m.return_type, || {
                            format!("interface `{}` method `{}` return type", name, m.name)
                        });
                        for p in &m.params {
                            assert_ty_no_error(&p.ty, || {
                                format!(
                                    "interface `{}` method `{}` param `{}`",
                                    name, m.name, p.name
                                )
                            });
                        }
                    }
                }
                HirTypeDef::Enum { .. } | HirTypeDef::Alias { .. } => {}
            }
        }
    }

    /// Return the direct base-class `TypeId` of a class type, if any.
    /// Returns `None` for non-class types and root classes.
    pub fn class_base(&self, id: TypeId) -> Option<TypeId> {
        match self.types.get(id.0 as usize)?.1 {
            HirTypeDef::Class { base, .. } => base,
            HirTypeDef::Struct { .. }
            | HirTypeDef::Interface { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => None,
        }
    }

    /// Return the `FunctionId` of the first method named `method_name`
    /// on class `class_id`. Checks `methods` on the `Class` variant;
    /// returns `None` if the type is not a class or has no such method.
    ///
    /// Compares name suffixes via slices against the `LLVM_SEP`
    /// byte — zero allocations per candidate, O(M) scan.
    pub fn method_fn_id(&self, class_id: TypeId, method_name: &str) -> Option<FunctionId> {
        let HirTypeDef::Class { methods, .. } = &self.types.get(class_id.0 as usize)?.1 else {
            return None;
        };
        let sep = crate::naming::LLVM_SEP.as_bytes();
        debug_assert_eq!(sep.len(), 1, "LLVM_SEP must be single-byte ASCII");
        let sep_byte = sep[0];
        methods.iter().copied().find(|&fid| {
            let Some(f) = self.functions.get(fid.0 as usize) else {
                return false;
            };
            let suffix_len = method_name.len() + 1; // +1 for the separator
            if f.name.len() < suffix_len {
                return false;
            }
            let start = f.name.len() - suffix_len;
            let bytes = f.name.as_bytes();
            bytes[start] == sep_byte && &f.name[start + 1..] == method_name
        })
    }

    /// Verify that every `FunctionId` referenced inside type definitions
    /// points to a valid entry in `self.functions`.
    ///
    /// Only active in debug builds; called by the HIR builder after
    /// construction to catch dangling references early.
    #[cfg(debug_assertions)]
    pub fn validate_references(&self) {
        for (type_id, def) in &self.types {
            if let HirTypeDef::Class { methods, .. } = def {
                for &mid in methods {
                    assert!(
                        (mid.0 as usize) < self.functions.len(),
                        "Class TypeId({}) references FunctionId({}) which is out of range \
                         (program has {} functions)",
                        type_id.0,
                        mid.0,
                        self.functions.len()
                    );
                }
            }
        }
    }
}

/// Recursive check: `HirType::Error` must not appear anywhere in
/// the tree. Used by `assert_well_formed`.
#[cfg(debug_assertions)]
fn assert_ty_no_error(ty: &HirType, label: impl FnOnce() -> String) {
    if contains_error(ty) {
        panic!(
            "HirType::Error leaked into {}; sema must have emitted a diagnostic \
             and returned before reaching `assert_well_formed`",
            label()
        );
    }
}

#[cfg(debug_assertions)]
fn contains_error(ty: &HirType) -> bool {
    match ty {
        HirType::Error => true,
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::Borrow(inner)
        | HirType::Nullable(inner)
        | HirType::Range(inner)
        | HirType::AsyncFuture(inner)
        | HirType::Future(inner) => contains_error(inner),
        HirType::ArenaRef(inner, _) => contains_error(inner),
        HirType::Array { elem, .. } => contains_error(elem),
        HirType::Tuple(elems) => elems.iter().any(contains_error),
        HirType::Function(sig) => {
            sig.params.iter().any(contains_error) || contains_error(&sig.return_type)
        }
        HirType::Vec { elem, .. } => contains_error(elem),
        HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Unit
        | HirType::String
        | HirType::User(_)
        | HirType::TypeParam(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
