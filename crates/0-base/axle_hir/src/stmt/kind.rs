//! [`HirStmtKind`] — the statement catalogue.
//!
//! The source-mirror variants and the compiler-inserted scope-exit releases
//! share one enum so every walker is exhaustive over both; the payload structs
//! they carry live in [`super::payloads`]. Entry: a lowering or a drop pass
//! builds a variant. Exit: every reader matches it without a wildcard.

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::ArrayElementCleanup;

use super::{
    HirArrayCopyStmt, HirArrayFillStmt, HirArrayMoveStmt, HirBlock, HirDoWhileStmt, HirForLoopStmt,
    HirForOfStmt, HirIfStmt, HirStmt, HirSuperCall, HirSynchronizedStmt, HirThrowStmt,
    HirTryCatchStmt, HirVariableDecl, HirWhileStmt, NestedItemRef, ReleasedStorage,
};
use crate::expr::{EnvTier, HirExpr, OwnedEnvField};

/// Every statement shape the AST can produce. Mirror of
/// `axle_ast::statement::StatementKind` with fields re-typed for HIR.
///
/// NOTE: Nested `Declaration` statements (functions/classes/… inside
/// a block) are represented via the `NestedItem` carrier; the full
/// declaration types live on `HirProgram`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum HirStmtKind {
    /// `let x : T = init;`  /  `const x : T = init;`.
    VariableDecl(HirVariableDecl),

    /// Expression emitted for its side effects (`call();`, `x + 1;`).
    Expression(HirExpr),

    /// `return;` / `return expr;`.
    Return(Option<HirExpr>),

    /// `if cond { then } else { else_branch }` / chained else-if.
    If(HirIfStmt),

    /// `while cond { body }`.
    While(HirWhileStmt),

    /// `do { body } while cond`.
    DoWhile(HirDoWhileStmt),

    /// Classic C-style `for (init; cond; update) { body }`.
    ForLoop(HirForLoopStmt),

    /// `for x of iterable { body }` — value iteration.
    ForOf(HirForOfStmt),

    /// `break;`.
    Break,

    /// `continue;`.
    Continue,

    /// Leaves the innermost `try` whose protected body encloses this statement,
    /// then runs the block, which never falls through: it ends in the `return`,
    /// `break`, `continue` or `throw` that was leaving.
    ///
    /// Written by `drop_insertion` where such an exit still has user code to run
    /// once it is out: the `finally` of that `try`, or a `defer` registered
    /// around it. The block sits in the body it leaves, so what it reads is what
    /// the exit saw, but no handler of that `try` receives what it raises.
    LeaveTry(HirBlock),

    /// `throw expr;`.
    Throw(HirThrowStmt),

    /// `try { try_block } catch e : T { body } …`.
    TryCatch(HirTryCatchStmt),

    /// `synchronized (lock) { body }` — the lock expression is required.
    Synchronized(HirSynchronizedStmt),

    /// `defer stmt;` — run `stmt` at scope exit (LIFO).
    Defer(Box<HirStmt>),

    /// `drop expr;`.
    Free(HirExpr),

    /// Compiler-inserted release of a dynamic-array buffer with an
    /// optional per-element cleanup walk. When `element_cleanup` is
    /// not [`ArrayElementCleanup::None`], codegen emits a
    /// `for-i in 0..len` loop **before** `libc::free(ptr)` so the
    /// refcount header or destructor of every non-null slot runs
    /// before the buffer is freed.
    ///
    /// Boundary vs [`Self::DropArray`]: the distinction is the presence
    /// of a per-element cleanup. `FreeArray` is for arrays of elements
    /// that need a slot walk (`Shared<U>` / class-with-dtor), always
    /// header-prefixed; `DropArray` is for POD / value buffers with no
    /// element cleanup and a variable header / free tier. Routing a POD
    /// array here (or a class array there) is the latent miscompile to
    /// avoid.
    FreeArray {
        ptr: HirExpr,
        element_cleanup: ArrayElementCleanup,
    },

    /// Compiler-inserted reclaim of a single owned array slot **before**
    /// a mutator overwrites it. `place` is the `receiver[idx]` read of the
    /// slot about to be stored into (a [`crate::expr::HirExprKind::Index`]);
    /// codegen loads the current value, skips a null slot, and applies
    /// `cleanup` to release the displaced element. Reuses the same
    /// [`ArrayElementCleanup`] dispositions the `FreeArray` per-slot walk
    /// emits (`FreeString` frees an owned `string`, `RefcountDec` decs a
    /// co-owned `Shared<U>`, `DtorThenFree` tears down an owned class,
    /// `TraitObject` dispatches on a `Trait` slot's `__type_id`), so there
    /// is no reclaim-specific runtime call.
    ///
    /// Inserted by `axle_sema`'s per-instantiation reclaim rewrite (sibling
    /// of the element store-inc) only in a **public collection mutator**,
    /// never an internal rehash/grow helper — a helper store is fed a
    /// *moved* element, so reclaiming it would double-free. Closes the
    /// put-overwrite / remove-then-reuse element leak.
    ReclaimSlot {
        place: HirExpr,
        cleanup: ArrayElementCleanup,
    },

    /// Compiler-inserted release of an owned `AxleString` buffer
    /// (`axle_string_free(ptr)`). Inserted at the scope exit of
    /// every binding sema flagged as owning an FFI-returned string.
    StringFree(HirExpr),

    /// Removal of a lock's entry from the runtime registry
    /// (`axle_mutex_destroy(lock_ptr)`). No sema pass emits it: the registry
    /// evicts an entry on its last unlock, and the language has no lock type
    /// whose scope exit would ask for one.
    MutexDestroy(HirExpr),

    /// Compiler-inserted release of a stdlib **handle-class** instance
    /// (an `i64` box address — `HirType::User(id)` with
    /// `id ∈ stdlib_handle_classes`) at its owning scope-exit. `handle`
    /// reads the owning local; `teardown` is the class's native `__release`
    /// FFI [`axle_hir_core::ids::FunctionId`] — *not* its `close`, which releases the
    /// resource and which the `Closeable` contract lets a program call twice —
    /// resolved once by
    /// `axle_sema_passes::hir_passes::drop_insertion` off
    /// [`crate::program::HirProgram::stdlib_handle_teardowns`] and copied here so
    /// codegen needs no second lookup. Codegen lowers it to a single
    /// `__release(handle)` call: the throwing FFI's exception slot and its
    /// (never-taken) post-call poll ride the ordinary call path, yet the
    /// statement is invisible to the non-silence exception checker —
    /// exactly like [`Self::StackDtor`] carrying a throwing user `~T()`.
    ///
    /// Emitted for a **single owner** only. A `let m2 = m` alias copies the
    /// scalar `i64`, so drop-insertion collapses the alias onto the backing
    /// local (registering NO second teardown) the way it collapses a
    /// `Weak<T>` slot — otherwise the shared handle would be released twice
    /// (`handles::release` reconstructs a `Box`, so a double call is a
    /// double-free / SIGSEGV, never a silent no-op).
    CloseStdlibHandle {
        handle: HirExpr,
        teardown: FunctionId,
    },

    /// Compiler-inserted release of a `Future<T>` handle whose task nobody
    /// joins, at the exit of the frame that dropped it (`axle_coro_cancel`).
    /// `handle` reads the owning local — an `i64` box address, like every
    /// other handle.
    ///
    /// A task that is never awaited outlives every name to it: the result it
    /// settles (an owned `string`, object or `T[]`) is filed for an awaiter
    /// that never comes. The cancel verb releases that result at handle death
    /// — it abandons a live task (the outcome is released when it settles) and
    /// releases a settled one outright — so the value a program abandons is
    /// freed rather than stranded.
    ///
    /// Stamped by `axle_sema`'s drop-insertion on a `Future<T>` local a launch
    /// (`spawn`, a call to a machine) minted and no exit of the function reads
    /// again — the handle that dies with its frame, untouched. A handle handed
    /// on (awaited, stored, returned, passed) is read, so no cancel is stamped
    /// and codegen leaves the runtime's row alone. The cancel skips a handle
    /// whose row is already gone, so it is a no-op on every path that consumed
    /// the handle first.
    CancelFutureHandle { handle: HirExpr },

    /// Compiler-inserted destructor call for a stack-promoted user
    /// class instance at frame pop. Emits `<class>::__dtor(ptr)`
    /// without an accompanying `free` — the alloca is reclaimed by
    /// the LLVM frame.
    StackDtor { class: TypeId, ptr: HirExpr },

    /// Compiler-inserted teardown of a heap `HeapOwned<T>` object at
    /// scope exit: the class destructor when there is one, then the
    /// release of the allocation. Distinct from [`Self::StackDtor`] (dtor
    /// only, no free) and [`Self::FreeArray`] (array layout, header
    /// offset). `ptr` is the single allocation — no `[capacity|length]`
    /// header. When `nullable` is `true` the operand is
    /// `Nullable<HeapOwned<T>>` (e.g. the value `unshare`
    /// recovers) and codegen guards the teardown behind a null check.
    /// Inserted only for bindings whose init is a real heap allocation
    /// (never a stack/arena-promoted one — freeing those corrupts the
    /// frame), so this release is always the sole one.
    ///
    /// **`class_id` is the class of the object, not the presence of a
    /// destructor.** It is `Some` whenever the pointee is a class, POD or
    /// not, and `None` only for a non-class pointee such as
    /// `HeapOwned<i32>`.
    ///
    /// The two are different questions, and the field answers the first. A
    /// release site that needs a size, a layout or a tier gets it from the
    /// class; whether a destructor runs is asked of the member registry,
    /// which is the thing that knows. Both answers reach the same emitted
    /// release for a class with no destructor, so nothing observable rests on
    /// the distinction — it is stated because a field carrying the *second*
    /// question under the name of the first hands a release site the wrong
    /// fact on the one axis where wrong is a mismatched free rather than a
    /// slower program.
    DropOwnedObject {
        class_id: Option<TypeId>,
        ptr: HirExpr,
        nullable: bool,
    },

    /// Compiler-inserted teardown of a **trait-typed owned binding** at scope
    /// exit. A `Trait` value is a bare object pointer whose concrete class
    /// is known only at run time, so no single destructor can be named: codegen
    /// loads the object's `__type_id` and dispatches over the trait's
    /// declarers (`HirProgram::trait_impl_closure`), running each class's
    /// destructor (when it has one) before releasing the
    /// object.
    ///
    /// The emitted statement carries only the trait; the declarer set and
    /// each class's destructor are facts sema already published. Inserted only
    /// for a binding the release ledger proved this scope solely owns — a fresh
    /// allocation, a call proven to hand its result over, or an `own`
    /// parameter — never for a trait-typed value read out of a field or an array,
    /// which is a second name for an object its container releases. The trait's
    /// one shared release function (`HirProgram::trait_destroy_fns`) carries one
    /// with `nullable: true`; every other release site calls it.
    DropTraitObject {
        trait_id: TypeId,
        ptr: HirExpr,
        nullable: bool,
    },

    /// Compiler-inserted teardown of a payload-bearing enum **local** at
    /// scope exit: load the tag, switch on the discriminant, and free the
    /// active variant's owning fields (a `string` is `axle_string_free`d).
    /// The enum is an inline value-type union, so there is no allocation to
    /// free — only the embedded owned resources. It names the storage and not a
    /// value: the release reads the tag and the fields where they are.
    DropEnumPayload {
        storage: ReleasedStorage,
        enum_ty: TypeId,
    },

    /// Compiler-inserted teardown of a heap **array buffer** local at
    /// scope exit (`T[N](v)` / `new T[n]`, which would otherwise
    /// leak). Frees the backing allocation tier-correctly:
    /// - `has_header` → the libc base is `ptr - ARRAY_HEADER_SIZE` (the
    ///   `[capacity|length]` prefix of `new T[n]`); otherwise the
    ///   base is `ptr` (`T[N](v)` carries no header).
    /// - `free_size = Some(n)` → `__axle_runtime_huge_free(base, n)`
    ///   (munmap the mmap'd huge buffer with its exact original size);
    ///   `None` → `libc::free(base)`.
    ///
    /// Registered only for a uniquely-owned heap array local (not
    /// stack-promoted, not aliased / moved out / returned / explicitly
    /// freed), so this free is the sole release. Element cleanup is not
    /// emitted here — these are POD / value buffers; class-element
    /// arrays go through [`Self::FreeArray`].
    DropArray {
        ptr: HirExpr,
        has_header: bool,
        free_size: Option<u64>,
    },

    /// Compiler-inserted teardown of a capturing closure's environment at
    /// scope exit. `storage` is where the binding keeps the closure's fat
    /// `{ code, env }` value; codegen loads it, extracts the `env` half,
    /// and — for a `Heap` tier — `libc::free`s it. A `Stack`-tier
    /// environment is reclaimed with the frame, so drop-insertion emits
    /// this statement only for the `Heap` tier (never `Stack`).
    ///
    /// Inserted only for a uniquely-owned heap-env closure local (not
    /// escaping via return, not moved into a callee), so this free is the
    /// sole release — the anti-double-free discipline the integration
    /// corpus guards.
    ///
    /// A `Heap` environment that captured a `Shared<T>` by co-ownership
    /// (`refcount_on_capture`) must release each such field's strong
    /// reference before freeing the buffer: `owned_fields` names those
    /// fields and `field_tys` is the full environment struct layout codegen
    /// GEPs into. Both are stamped by drop-insertion from the returned
    /// closure's capture set — codegen never re-derives which fields own a
    /// refcount (CONV-001). Empty for a scalar-only environment.
    DropClosureEnv {
        storage: ReleasedStorage,
        tier: EnvTier,
        /// The environment struct's field types, in capture order — the
        /// layout codegen builds the struct type from to GEP an owned
        /// field. Empty when no field needs a per-field decrement.
        field_tys: Vec<HirType>,
        /// The co-owned `Shared<T>` fields to `RefcountDec` before freeing
        /// the environment buffer. Empty for a scalar-only environment.
        owned_fields: Vec<OwnedEnvField>,
    },

    /// `super(args);` — inside a derived-class constructor.
    SuperCall(HirSuperCall),

    /// `{ nested block }`.
    Block(HirBlock),

    /// `for i of lo..hi { dst[i] = byte_const; }` — recognised by
    /// sema's `hir_passes::idioms::array_idioms` pass and codegen-lowered to
    /// a single `@llvm.memset` call. The `value` is HIR-known to be
    /// byte-replicable for `elem_ty`.
    ArrayFill(HirArrayFillStmt),

    /// `for i of lo..hi { dst[i] = src[i]; }` — recognised by sema's
    /// `hir_passes::idioms::array_idioms` pass and codegen-lowered to a
    /// single `@llvm.memcpy` call. `dst` and `src` are pointer-like
    /// receivers of the same `elem_ty`.
    ArrayCopy(HirArrayCopyStmt),

    /// `for i of lo..hi { a[i + dst_offset] = a[i + src_offset]; }` —
    /// a same-array affine index shift recognised by sema's
    /// `hir_passes::idioms::array_idioms` pass and codegen-lowered to a
    /// single `@llvm.memmove` call. See [`HirArrayMoveStmt`] for the
    /// direction invariant that makes this rewrite sound.
    ArrayMove(HirArrayMoveStmt),

    /// A nested `fn` appearing inside a function body. Stored by its
    /// HirProgram index so the statement list stays shallow.
    ///
    /// **Closure-capture is unsupported**: a nested `fn` lowered to
    /// a top-level [`crate::program::HirFunction`] cannot reach the enclosing
    /// function's locals. Sema emits E0002 (`undefined_variable`)
    /// when the body refers to an outer binding. A nested type is refused
    /// at lowering with E0705, and the [`NestedItemRef::Type`] variant is a
    /// hand-built-HIR backstop codegen rejects as an internal error
    /// (`NESTED_TYPE_LEAKED_PAST_SEMA`).
    NestedItem(NestedItemRef),

    /// Sema emitted a diagnostic on this statement but kept the block
    /// walkable for further error collection. Codegen must not see this
    /// in a valid compilation — encountering it is an ICE analogous to
    /// `HirExprKind::Error`.
    Error,
}
