//! `HirStmt` / `HirBlock` — statement-level HIR.
//!
//! Most variants mirror the AST's `StatementKind` (locals re-typed by
//! `LocalId`, types by `HirType`, children as `HirExpr` / `HirStmt`).
//! Beyond those source-mirror variants, `HirStmtKind` carries a family
//! of *compiler-inserted* scope-exit releases — `Free`, `FreeArray`,
//! `DropArray`, `StringFree`, `MutexDestroy`, `StackDtor`,
//! `CloseStdlibHandle`, `CancelFutureHandle`, `DropOwnedObject`,
//! `DropTraitObject`, `DropEnumPayload` — synthesised by the
//! drop-insertion passes; these have no source equivalent. Decoration
//! like `span` stays on every node for diagnostics.
//!
//! Payload structs and the small enums (`HirForPattern`,
//! `HirCatchClause`, `NestedItemRef`) live in
//! [`payloads`] and are re-exported here so
//! consumers keep their `use axle_hir::stmt::HirIfStmt` etc imports
//! unchanged. `FreeArray`'s per-slot cleanup discriminator and the evidence
//! its classifier requires live in [`element_cleanup`], for the same reason
//! and with the same re-export.

mod block;
mod bounds_precheck;
mod bulk_array;
mod element_cleanup;
mod inclusive_step;
mod loop_unroll;
mod loops;
mod once_evaluated;
mod payloads;
mod released_object;
mod scope_state;
mod select_diamond;
mod side_effect;
mod trip_count;

pub use bounds_precheck::{HirBoundsPrecheck, HirPrecheckLevel, HirPrecheckWindow};
pub use bulk_array::BulkArrayOperands;
pub use element_cleanup::{ArrayElementCleanup, ElementOwnership, SlotOwnership};
pub use inclusive_step::InclusiveStep;
pub use loop_unroll::LoopUnrollDirective;
pub use loops::{HirLoop, HirLoopMut};
pub use payloads::{
    ArrayBulkMode, BulkBounds, ColdArm, FillByte, HirArrayCopyStmt, HirArrayFillStmt,
    HirArrayMoveStmt, HirCatchClause, HirDoWhileStmt, HirElse, HirElseRef, HirForLoopStmt,
    HirForOfStmt, HirForPattern, HirIfStmt, HirLoopMeta, HirSuperCall, HirSynchronizedStmt,
    HirThrowStmt, HirTryCatchStmt, HirVariableDecl, HirWhileStmt, NestedItemRef,
};
pub use select_diamond::BranchPredictability;
pub use side_effect::StmtSideEffect;
pub use trip_count::HirTripCount;

use axle_diagnostics::Span;

use crate::expr::{EnvTier, HirExpr, HirExprKind, OwnedEnvField};
use crate::ids::{FunctionId, LocalId, TypeId};
use crate::program::DataInit;
use crate::ty::HirType;

/// A sequence of statements — the body of a function, block
/// expression, `if`-branch, loop body, etc.
///
/// `stmts` captures side-effects only; the optional tail expression
/// in `result` carries the block's return value when it's used in
/// expression position (e.g. `let x = { compute(); answer };`). A
/// plain block without trailing expression has `result: None` and
/// is typed `HirType::Unit` by the containing expression / function.
#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirBlock {
    pub stmts: Vec<HirStmt>,
    /// Trailing expression: its value is the block's value.
    /// `None` for statement-position blocks.
    pub result: Option<Box<HirExpr>>,
    pub span: Span,
}

/// A typed statement — carries a span plus its variant-specific data.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirStmt {
    pub span: Span,
    pub kind: HirStmtKind,
}

impl HirStmt {
    /// Wrap a statement `kind` with its source `span`.
    pub fn new(kind: HirStmtKind, span: Span) -> Self {
        Self { span, kind }
    }

    /// The declaration this statement is, when it is a `let`.
    pub fn as_variable_decl(&self) -> Option<&HirVariableDecl> {
        let HirStmtKind::VariableDecl(decl) = &self.kind else {
            return None;
        };
        Some(decl)
    }

    /// This release with a guard against a null operand, whatever the operand's
    /// type says: the scope-exit release of a local may trust a strict owned
    /// type, but a local a `drop` names can hold what a slot read left null.
    /// Only an object release has a guard to widen; every other statement is
    /// returned as it was.
    pub fn guarded_against_null(mut self) -> Self {
        if let HirStmtKind::DropOwnedObject { nullable, .. }
        | HirStmtKind::DropTraitObject { nullable, .. } = &mut self.kind
        {
            *nullable = true;
        }
        self
    }

    /// Stamp that the array a `let` statement allocates may start uninitialised —
    /// `uninit_ok` on a `T[N]`, [`DataInit::Unzeroed`] on a `new T[n]` — the
    /// facts' one write door, shared by the two passes that prove the zero-fill
    /// dead (`unzeroed_alloc` and the calloc elision of `array_idioms`). A statement
    /// that declares no array carries no such fact and is left untouched, and so
    /// is a `new T[n]` whose element owns something a stale slot could release.
    pub fn set_declared_array_uninit_ok(&mut self) {
        let HirStmtKind::VariableDecl(decl) = &mut self.kind else {
            return;
        };
        let Some(init) = decl.init.as_mut() else {
            return;
        };
        if let HirExprKind::ArrayRepeat { uninit_ok, .. } = &mut init.kind {
            *uninit_ok = true;
        } else if let HirExprKind::NewArray(array) = &mut init.kind {
            if array.may_start_unzeroed() {
                array.set_data_init(DataInit::Unzeroed);
            }
        }
    }
}

/// Every statement shape the AST can produce. Mirror of
/// `axle_ast::StatementKind` with fields re-typed for HIR.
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
    /// slot about to be stored into (a [`crate::HirExprKind::Index`]);
    /// codegen loads the current value, skips a null slot, and applies
    /// `cleanup` to release the displaced element. Reuses the same
    /// [`ArrayElementCleanup`] dispositions the `FreeArray` per-slot walk
    /// emits (`FreeString` frees an owned `string`, `RefcountDec` decs a
    /// co-owned `Shared<U>`, `DtorThenFree` tears down an owned class,
    /// `TraitObject` dispatches on a `dyn Trait` slot's `__type_id`), so there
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

    /// Compiler-inserted release of a `Mutex` runtime registry
    /// entry (`axle_mutex_destroy(lock_ptr)`). Inserted at the
    /// owning scope-exit of every `let lock = new Mutex()` so the
    /// per-key registry never grows past the live lock set.
    MutexDestroy(HirExpr),

    /// Compiler-inserted release of a stdlib **handle-class** instance
    /// (an `i64` registry index — `HirType::User(id)` with
    /// `id ∈ stdlib_handle_classes`) at its owning scope-exit. `handle`
    /// reads the owning local; `teardown` is the class's native `__release`
    /// FFI [`crate::ids::FunctionId`] — *not* its `close`, which releases the
    /// resource and which the `Closeable` contract lets a program call twice —
    /// resolved once by
    /// `axle_sema::hir_passes::drop_insertion` off
    /// [`crate::HirProgram::stdlib_handle_teardowns`] and copied here so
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
    /// `handle` reads the owning local — an `i64` registry index, like every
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
    /// (`spawn`, an `async fn` call) minted and no exit of the function reads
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
    /// exit. A `dyn Trait` value is a bare object pointer whose concrete class
    /// is known only at run time, so no single destructor can be named: codegen
    /// loads the object's `__type_id` and dispatches over the trait's
    /// implementers (`HirProgram::trait_impl_closure`), running each class's
    /// destructor (when it has one) before releasing the
    /// object.
    ///
    /// The emitted statement carries only the trait; the implementer set and
    /// each class's destructor are facts sema already published. Inserted only
    /// for a binding the release ledger proved this scope solely owns — a fresh
    /// allocation, a call proven to hand its result over, or an `own`
    /// parameter — never for a `dyn` value read out of a field or an array,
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
    /// free — only the embedded owned resources. Carried as a `LocalId` so
    /// codegen reads the binding's alloca directly (the value is a struct,
    /// not a pointer).
    DropEnumPayload { local: LocalId, enum_ty: TypeId },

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
    /// scope exit. `env_local` is the binding holding the closure's fat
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
        env_local: LocalId,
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
    /// sema's `transforms::array_idioms` pass and codegen-lowered to
    /// a single `@llvm.memset` call. The `value` is HIR-known to be
    /// byte-replicable for `elem_ty`.
    ArrayFill(HirArrayFillStmt),

    /// `for i of lo..hi { dst[i] = src[i]; }` — recognised by sema's
    /// `transforms::array_idioms` pass and codegen-lowered to a
    /// single `@llvm.memcpy` call. `dst` and `src` are pointer-like
    /// receivers of the same `elem_ty`.
    ArrayCopy(HirArrayCopyStmt),

    /// `for i of lo..hi { a[i + dst_offset] = a[i + src_offset]; }` —
    /// a same-array affine index shift recognised by sema's
    /// `transforms::array_idioms` pass and codegen-lowered to a
    /// single `@llvm.memmove` call. See [`HirArrayMoveStmt`] for the
    /// direction invariant that makes this rewrite sound.
    ArrayMove(HirArrayMoveStmt),

    /// A nested `fn` appearing inside a function body. Stored by its
    /// HirProgram index so the statement list stays shallow.
    ///
    /// **Closure-capture is unsupported**: a nested `fn` lowered to
    /// a top-level [`crate::HirFunction`] cannot reach the enclosing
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expr::{HirAssignExpr, HirExprKind};
    use crate::ids::{HirNodeId, LocalId};
    use crate::HirLValue;

    #[test]
    fn empty_block_construction() {
        let b = HirBlock::empty(Span::dummy());
        assert!(b.stmts.is_empty());
    }

    #[test]
    fn break_continue_kinds() {
        let brk = HirStmt::new(HirStmtKind::Break, Span::dummy());
        let cont = HirStmt::new(HirStmtKind::Continue, Span::dummy());
        assert!(matches!(brk.kind, HirStmtKind::Break));
        assert!(matches!(cont.kind, HirStmtKind::Continue));
    }

    #[test]
    fn for_pattern_variants() {
        let _ = HirForPattern::Identifier(LocalId::new(0));
        let _ = HirForPattern::Destructure(vec![LocalId::new(1), LocalId::new(2)]);
    }

    fn int_literal(n: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(n),
        )
    }

    /// An accepted tail becomes the last statement and the block yields nothing.
    #[test]
    fn test_settle_result_as_statement_moves_an_accepted_tail() {
        let leading = HirStmt::new(HirStmtKind::Break, Span::dummy());
        let mut block = HirBlock::with_result(vec![leading], int_literal(1), Span::dummy());
        block.settle_result_as_statement(|_| true);
        assert!(block.result.is_none());
        assert!(matches!(
            block.stmts.last().map(|s| &s.kind),
            Some(HirStmtKind::Expression(_))
        ));
        assert_eq!(block.stmts.len(), 2, "the tail goes after what was there");
    }

    /// A refused tail stays: the block's value is not the caller's to take.
    #[test]
    fn test_settle_result_as_statement_keeps_a_refused_tail() {
        let mut block = HirBlock::with_result(Vec::new(), int_literal(1), Span::dummy());
        block.settle_result_as_statement(|_| false);
        assert!(block.result.is_some());
        assert!(block.stmts.is_empty());
    }

    /// A block with no tail has nothing to settle and never asks.
    #[test]
    fn test_settle_result_as_statement_without_a_tail_asks_nothing() {
        let mut block = HirBlock::empty(Span::dummy());
        block.settle_result_as_statement(|_| true);
        assert!(block.stmts.is_empty());
    }

    /// `single_assign` answers the body's shape only — one expression
    /// statement, no tail. A second statement, a tail expression or a
    /// non-assignment statement each leave it `None`.
    #[test]
    fn test_single_assign_matches_only_a_lone_assignment_statement() {
        fn int(n: i128) -> HirExpr {
            HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::IntLiteral(n),
            )
        }
        fn assign_stmt() -> HirStmt {
            HirStmt::new(
                HirStmtKind::Expression(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::Assign(HirAssignExpr {
                        target: HirLValue::Local(LocalId::new(0)),
                        value: Box::new(int(1)),
                    }),
                )),
                Span::dummy(),
            )
        }
        assert!(HirBlock::new(vec![assign_stmt()], Span::dummy())
            .single_assign()
            .is_some());
        assert!(
            HirBlock::new(vec![assign_stmt(), assign_stmt()], Span::dummy())
                .single_assign()
                .is_none()
        );
        assert!(
            HirBlock::with_result(vec![assign_stmt()], int(0), Span::dummy())
                .single_assign()
                .is_none()
        );
        assert!(HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(int(1)), Span::dummy())],
            Span::dummy()
        )
        .single_assign()
        .is_none());
    }
}
