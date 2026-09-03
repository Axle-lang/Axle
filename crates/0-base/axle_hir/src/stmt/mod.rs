//! `HirStmt` / `HirBlock` — statement-level HIR.
//!
//! Most variants mirror the AST's `StatementKind` (locals re-typed by
//! `LocalId`, types by `HirType`, children as `HirExpr` / `HirStmt`).
//! Beyond those source-mirror variants, `HirStmtKind` carries a family
//! of *compiler-inserted* scope-exit releases — `Free`, `FreeArray`,
//! `DropArray`, `StringFree`, `MutexDestroy`, `StackDtor`,
//! `DropOwnedObject`, `DropEnumPayload` — synthesised by the
//! drop-insertion passes; these have no source equivalent. Decoration
//! like `span` stays on every node for diagnostics.
//!
//! Payload structs and the small enums (`HirForPattern`,
//! `HirCatchClause`, `HirResourceDecl`, `NestedItemRef`) live in
//! [`payloads`] and are re-exported here so
//! consumers keep their `use axle_hir::stmt::HirIfStmt` etc imports
//! unchanged.

mod loop_unroll;
mod payloads;
mod trip_count;

pub use loop_unroll::LoopUnrollDirective;
pub use trip_count::HirTripCount;

pub use payloads::{
    ArrayBulkMode, ColdArm, FillByte, HirArrayCopyStmt, HirArrayFillStmt, HirArrayMoveStmt,
    HirBoundsPrecheck, HirCatchClause, HirDoWhileStmt, HirElse, HirElseRef, HirForLoopStmt,
    HirForOfStmt, HirForPattern, HirIfStmt, HirLoopMeta, HirResourceDecl, HirSuperCall,
    HirSynchronizedStmt, HirThrowStmt, HirTryCatchStmt, HirTryResourcesStmt, HirVariableDecl,
    HirWhileStmt, NestedItemRef,
};

use crate::expr::HirExpr;
use crate::ids::{LocalId, TypeId};
use crate::ty::HirType;
use axle_diagnostics::Span;

/// Per-element cleanup discriminator for [`HirStmtKind::FreeArray`].
///
/// Sema's cleanup classifier picks one variant per `T[]` binding at
/// scope exit based on the element type. Codegen consumes the
/// discriminator in `alloc::array_free::lower_free_array` to emit
/// the matching per-slot LLVM IR.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ArrayElementCleanup {
    /// POD element type — slot release is a no-op, only the array
    /// buffer is freed.
    None,
    /// `Shared<U>` element — `axle_refcount_decrement(slot)` runs on
    /// every non-null slot; on the `== 1` (last-strong) branch codegen
    /// calls U's destructor (when `Some` — the class has one registered)
    /// before `axle_shared_free(slot)`. The runtime's `axle_shared_free`
    /// only releases storage; the user destructor is the compiler's
    /// responsibility, so the class id rides here for codegen to look up.
    /// `None` for a `Shared<U>` whose `U` has no destructor (POD payload).
    ///
    /// The second field is the atomic-vs-plain decrement shape — see
    /// [`crate::HirExprKind::RefcountInc`]'s `atomicity` contract. Defaults
    /// to [`crate::RefcountAtomicity::Atomic`]; `hir_analyses::thread_locality`
    /// stamps [`crate::RefcountAtomicity::Plain`] in place.
    RefcountDec(Option<TypeId>, crate::RefcountAtomicity),
    /// User class with a `drop()` destructor — the destructor is called
    /// on every non-null slot, followed by `libc::free(slot)`, before
    /// the buffer is freed.
    DtorThenFree(TypeId),
    /// Owned `string` element — `axle_string_free(slot)` runs on every non-null
    /// slot before the buffer is freed (bare type, no class id — CONV-016; safe
    /// on a literal's static tag and on a zeroed unwritten slot). Stamped only
    /// for a collection's backing element-owning `string[]` field, never a plain
    /// user `string[]` whose elements may alias or be borrowed.
    FreeString,
    /// `Weak<U>` element — a **non-owning** weak reference. Codegen emits the
    /// null-safe `axle_weak_decrement(slot)` on every non-null slot, never a
    /// strong release: freeing here would double-free the payload a live strong
    /// owner still holds. No class id / atomicity (mirror of the scalar-field
    /// [`crate::HirExprKind::WeakDec`]).
    WeakDec,
}

/// Whether an array's `string` elements are **owned** by the array (so
/// each live slot is freed at teardown) or **borrowed** (left alone).
///
/// Gates the `String => FreeString` classification in
/// [`ArrayElementCleanup::classify`]: only a collection's backing
/// `string[]` field, stamped as element-owning at generic instantiation,
/// frees its slots. A plain user `string[]` (a local, or a non-generic
/// field) stays [`ArrayElementCleanup::None`] — its elements may be
/// literals, borrows, or aliased into another owner, so freeing them
/// would risk a double-free. The bare positional signal is a two-variant
/// enum rather than a `bool` (CONV-015).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StringElemOwnership {
    /// The array owns its `string` slots — free each live one at teardown.
    Owned,
    /// The array borrows its `string` slots — leave them for their owner.
    Borrowed,
}

impl ArrayElementCleanup {
    /// Pick the per-slot cleanup for a dynamic-array element of type
    /// `elem`. `has_dtor(class)` reports whether a user class owns a
    /// destructor (explicit or synthesised).
    ///
    /// Order matters (see the inline comments): `Shared<U>` and then `Weak<U>`
    /// both match before the plain-class dtor lookup, so a class is routed by
    /// its ownership wrapper — refcount, weak-only, or `DtorThenFree` — and
    /// never dropped twice.
    ///
    /// The one classifier shared by `hir_passes::drop_insertion` (a
    /// local `T[]`'s scope-exit cleanup) and `hir_builder::synth_dtor`
    /// (an owned `T[]` field's destructor cleanup).
    ///
    /// `string_elems` gates the `String => FreeString` arm: a synthesised
    /// collection destructor passes [`StringElemOwnership::Owned`] for a
    /// backing `string[]` field stamped element-owning at instantiation;
    /// every other caller (a local `string[]`, a non-generic field) passes
    /// [`StringElemOwnership::Borrowed`], keeping the element unfreed. The
    /// class-element and `Shared<U>` arms don't consult it — their
    /// ownership is settled by the element type alone.
    pub fn classify(
        elem: &HirType,
        has_dtor: impl Fn(TypeId) -> bool,
        string_elems: StringElemOwnership,
    ) -> Self {
        if matches!(elem, HirType::HeapShared(_)) {
            // Carry the inner class id only when it owns a destructor, so
            // codegen runs it before `axle_shared_free` on the last drop.
            let class = elem.peel_class_id().filter(|&c| has_dtor(c));
            return Self::RefcountDec(class, crate::RefcountAtomicity::default());
        }
        // A `Weak<U>` element is a non-owning weak reference: release its weak
        // count only (`axle_weak_decrement`), never a strong dtor/free. This
        // arm MUST precede the `peel_class_id` dtor lookup below —
        // `peel_class_id` traverses `HeapWeak` down to `U`, so without it a
        // `Weak<UserClass>` whose `U` owns a `drop()` would misclassify as an
        // owned `DtorThenFree` and free `U` alongside its real strong owner
        // (double-free).
        if matches!(elem, HirType::HeapWeak(_)) {
            return Self::WeakDec;
        }
        if let Some(class) = elem.peel_class_id() {
            if has_dtor(class) {
                return Self::DtorThenFree(class);
            }
        }
        if matches!(elem, HirType::String) && matches!(string_elems, StringElemOwnership::Owned) {
            return Self::FreeString;
        }
        Self::None
    }
}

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

impl HirBlock {
    /// Statements at **every nesting depth** — a loop body, both `if` arms and a
    /// nested block all count. Rides [`crate::visitor::HirVisit`], so a new
    /// `HirStmtKind` is counted without anyone editing this (CONV-028).
    ///
    /// A property of the block, not of an analysis, which is why it lives here:
    /// two analyses asking a body's size must get one answer. When the count and
    /// a threshold it feeds are read in two places, the two can disagree about
    /// what a body costs while both look right.
    pub fn stmt_count(&self) -> usize {
        struct Counter {
            count: usize,
        }
        impl crate::visitor::HirVisit for Counter {
            fn visit_stmt(&mut self, stmt: &HirStmt) {
                self.count += 1;
                crate::visitor::walk_hir_stmt(self, stmt);
            }
        }
        let mut c = Counter { count: 0 };
        crate::visitor::walk_hir_block(&mut c, self);
        c.count
    }

    /// An empty statement-position block (no statements, no tail
    /// expression) carrying `span`.
    pub fn empty(span: Span) -> Self {
        Self {
            stmts: Vec::new(),
            result: None,
            span,
        }
    }

    /// A statement-position block holding `stmts` with no tail
    /// expression (its value is `Unit`).
    pub fn new(stmts: Vec<HirStmt>, span: Span) -> Self {
        Self {
            stmts,
            result: None,
            span,
        }
    }

    /// Construct a block with a trailing expression.
    pub fn with_result(stmts: Vec<HirStmt>, result: HirExpr, span: Span) -> Self {
        Self {
            stmts,
            result: Some(Box::new(result)),
            span,
        }
    }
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

    /// `try(resources) { body }` — try-with-resources.
    TryResources(HirTryResourcesStmt),

    /// `synchronized (lock) { body }` — `lock` is optional.
    Synchronized(HirSynchronizedStmt),

    /// `defer stmt;` — run `stmt` at scope exit (LIFO).
    Defer(Box<HirStmt>),

    /// `free(expr);`.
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
    /// co-owned `Shared<U>`, `DtorThenFree` tears down an owned class), so
    /// there is no reclaim-specific runtime call.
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
        teardown: crate::ids::FunctionId,
    },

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
    /// `Nullable<HeapOwned<T>>` (e.g. the value `Shared::try_unwrap`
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

    /// Compiler-inserted teardown of a payload-bearing enum **local** at
    /// scope exit: load the tag, switch on the discriminant, and free the
    /// active variant's owning fields (a `string` is `axle_string_free`d).
    /// The enum is an inline value-type union, so there is no allocation to
    /// free — only the embedded owned resources. Carried as a `LocalId` so
    /// codegen reads the binding's alloca directly (the value is a struct,
    /// not a pointer).
    DropEnumPayload { local: LocalId, enum_ty: TypeId },

    /// Compiler-inserted teardown of a heap **array buffer** local at
    /// scope exit (`T[N](v)` / `malloc<T>(n)`, which would otherwise
    /// leak). Frees the backing allocation tier-correctly:
    /// - `has_header` → the libc base is `ptr - ARRAY_HEADER_SIZE` (the
    ///   `[capacity|length]` prefix of `malloc<T>(n)`); otherwise the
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
        tier: crate::expr::EnvTier,
        /// The environment struct's field types, in capture order — the
        /// layout codegen builds the struct type from to GEP an owned
        /// field. Empty when no field needs a per-field decrement.
        field_tys: Vec<HirType>,
        /// The co-owned `Shared<T>` fields to `RefcountDec` before freeing
        /// the environment buffer. Empty for a scalar-only environment.
        owned_fields: Vec<crate::expr::OwnedEnvField>,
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

    /// A nested declaration (`fn`, `class`, `struct`, …) appearing
    /// inside a function body. Stored by its HirProgram index so the
    /// statement list stays shallow.
    ///
    /// **Closure-capture is unsupported**: a nested `fn` lowered to
    /// a top-level [`crate::HirFunction`] cannot reach the enclosing
    /// function's locals. Sema emits E0002 (`undefined_variable`)
    /// when the body refers to an outer binding. The
    /// [`NestedItemRef::Type`] variant is rejected by codegen with
    /// `Unsupported(UNSUPPORTED_NESTED_TYPE)` — only nested
    /// functions reach a real lowering.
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
    use crate::ids::LocalId;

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

    // ── ArrayElementCleanup::classify ───────────────────────────────
    //
    // The classifier picks the per-slot cleanup of a `T[]` at scope
    // exit. A wrong variant is a double-free (Shared + dtor fired
    // twice) or a leak (dtor never fired), so each branch is locked.

    #[test]
    fn test_classify_shared_with_dtor_carries_class_for_refcount() {
        let class = TypeId::new(7);
        let elem = HirType::HeapShared(Box::new(HirType::User(class)));
        // The inner class has a destructor → its id rides on the
        // refcount path so codegen fires the dtor before shared_free.
        let got =
            ArrayElementCleanup::classify(&elem, |c| c == class, StringElemOwnership::Borrowed);
        assert_eq!(
            got,
            ArrayElementCleanup::RefcountDec(Some(class), crate::RefcountAtomicity::default())
        );
    }

    #[test]
    fn test_classify_shared_pod_payload_refcount_without_class() {
        let class = TypeId::new(7);
        let elem = HirType::HeapShared(Box::new(HirType::User(class)));
        // No destructor on the inner class → refcount path with no id.
        let got = ArrayElementCleanup::classify(&elem, |_| false, StringElemOwnership::Borrowed);
        assert_eq!(
            got,
            ArrayElementCleanup::RefcountDec(None, crate::RefcountAtomicity::default())
        );
    }

    #[test]
    fn test_classify_bare_class_with_dtor_uses_dtor_then_free() {
        let class = TypeId::new(3);
        let elem = HirType::User(class);
        let got =
            ArrayElementCleanup::classify(&elem, |c| c == class, StringElemOwnership::Borrowed);
        assert_eq!(got, ArrayElementCleanup::DtorThenFree(class));
    }

    #[test]
    fn test_classify_pod_element_is_none() {
        let got =
            ArrayElementCleanup::classify(&HirType::I32, |_| true, StringElemOwnership::Owned);
        assert_eq!(got, ArrayElementCleanup::None);
    }

    #[test]
    fn test_classify_bare_class_without_dtor_is_none() {
        let class = TypeId::new(3);
        let elem = HirType::User(class);
        // A plain class with no destructor needs no slot cleanup.
        let got = ArrayElementCleanup::classify(&elem, |_| false, StringElemOwnership::Borrowed);
        assert_eq!(got, ArrayElementCleanup::None);
    }

    /// An owned `string` element (a collection's stamped backing field)
    /// frees each live slot via `FreeString`.
    #[test]
    fn test_classify_owned_string_element_uses_free_string() {
        let got =
            ArrayElementCleanup::classify(&HirType::String, |_| false, StringElemOwnership::Owned);
        assert_eq!(got, ArrayElementCleanup::FreeString);
    }

    /// A borrowed `string` element (a plain user `string[]`) is left
    /// alone — freeing a possibly-aliased element would double-free.
    #[test]
    fn test_classify_borrowed_string_element_is_none() {
        let got = ArrayElementCleanup::classify(
            &HirType::String,
            |_| false,
            StringElemOwnership::Borrowed,
        );
        assert_eq!(got, ArrayElementCleanup::None);
    }

    /// A `Weak<U>` element releases only its weak reference (`WeakDec`),
    /// never a strong dtor/free — a live strong owner still holds `U`.
    #[test]
    fn test_classify_weak_element_uses_weak_dec() {
        let elem = HirType::HeapWeak(Box::new(HirType::User(TypeId::new(4))));
        let got = ArrayElementCleanup::classify(&elem, |_| false, StringElemOwnership::Borrowed);
        assert_eq!(got, ArrayElementCleanup::WeakDec);
    }

    /// A `Weak<UserClass>` whose `U` owns a `drop()` MUST still classify as
    /// `WeakDec`, not `DtorThenFree`: the weak arm precedes the class dtor
    /// lookup, so the destructor never fires on a non-owning weak slot
    /// (which would double-free `U` alongside its real strong owner).
    #[test]
    fn test_classify_weak_of_dtor_class_stays_weak_dec_not_owned() {
        let class = TypeId::new(9);
        let elem = HirType::HeapWeak(Box::new(HirType::User(class)));
        let got =
            ArrayElementCleanup::classify(&elem, |c| c == class, StringElemOwnership::Borrowed);
        assert_eq!(got, ArrayElementCleanup::WeakDec);
    }
}
