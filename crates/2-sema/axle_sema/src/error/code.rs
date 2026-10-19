//! Numeric error codes — one variant per `Exxxx` slot.
//!
//! ## Retired / reserved slots
//!
//! - **E0007** — retired ; was only produced by a constructor helper
//!   that no pass called. Slot reservable for future re-use without
//!   re-numbering existing codes.
//! - **E0010** — reused for the definite-assignment rule: a read of
//!   a local that is uninitialised on every path reaching it (a
//!   `let x : T;` declared without an initialiser, never assigned
//!   before the read). Minted by `flow::definite_assignment`.
//! - **E0011** — an `@<name>` outside the closed vocabulary of
//!   `hir_builder::annotation`, or a value / field outside an annotation's
//!   closed set. Minted by `passes::annotation_check`.
//! - **E0012** — an annotation on a site it does not concern. Reuses a
//!   retired slot beside E0011, its sibling. Minted by
//!   `passes::annotation_check`.
//! - **E0020** — never minted (gap kept for symmetry with the
//!   pre-0021 unreachable diagnostic).
//! - **E0503, E0507, E0508** — reserved. E0507 is the unreachable-`free`
//!   rule, which needs a reachability analysis this walk does not
//!   perform; E0503 carries no rule; E0508 carries none either, since the
//!   refcount nodes it would count are inserted after the walk runs. The live set is
//!   E0501/E0502/E0504/E0505/E0506 — see the variants below.
//! - **E0702, E0703** — reserved (not yet assigned). The surrounding
//!   E0700/E0701/E0705 codes cover language-feature "not yet implemented"
//!   diagnostics; try-with-resources is lowered (a desugar into `let` +
//!   `defer`), so it needs no code, and both slots stay open for a future
//!   addition to the family.
//! - **E0607** — reserved for the generics / traits family.
//!   The live codes there are E0601 (unsatisfied bound), E0602
//!   (`match type` `unsupported` arm selected), E0603 (generic free-function
//!   type argument uninferable), E0604 (owned/heap element in a generic
//!   collection), E0605 (trait with no implementors used as a value type),
//!   E0606 (a class relies on a trait default through structural conformance,
//!   without an explicit `implements`), E0608 (type arguments on a non-generic
//!   function), E0609 (throwable implements a trait) and E0610 (a stdlib
//!   handle class implements a trait). E0607 stays open for a
//!   future monomorphisation diagnostic (ambiguous / orphan trait impl,
//!   non-dyn-compatible `dyn Trait`, …) and carries no enum variant until
//!   minted.
//!
//! ## E0001 — generic catch-all
//!
//! E0001 is used as a generic "type mismatch / shape mismatch"
//! catch-all by 25+ named-factory helpers (cf.
//! `error::msg::*` modules). Splitting into per-shape sub-codes (e.g.
//! arith mismatch, deref non-pointer) would be a user-observable
//! change and is intentionally deferred.

use std::fmt;

/// Semantic error code for classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorCode {
    E0001, // Type mismatch
    E0002, // Undefined variable
    E0003, // Duplicate declaration
    E0004, // Cannot assign to immutable / access violation
    E0005, // Unhandled exception
    E0006, // Wrong number of arguments
    E0008, // Break outside loop
    E0009, // Missing return value (bare `return;` in a non-void function)
    E0010, // Read of a possibly-uninitialized local (definite-assignment)
    E0011, // Unknown `@<name>` annotation on a declaration, method, or field
    E0012, // Annotation on a site it does not concern
    E0013, // Continue outside loop
    E0014, // Undefined type
    E0015, // Method not found on type
    E0016, // Field not found on type
    E0017, // Undefined namespace
    E0018, // Callee expression is not callable
    E0019, // Division by zero (literal RHS)
    E0021, // Unreachable code after a terminator
    E0022, // retired — was: instantiate abstract class (the `abstract` keyword was removed)
    E0023, // retired — was: abstract method in a non-abstract class
    E0024, // retired — was: non-abstract class leaves an inherited abstract method unimplemented
    E0025, // retired — was: call statically resolves to an abstract method
    E0026, // Class implements a trait but is missing one of its methods
    E0027, // Static member reached with `.` instead of `::`
    E0028, // Cross-crate item exists but is not `pub`
    E0029, // Class method signature does not match the trait contract
    E0030, // Method called through a trait is not in its contract
    E0031, // `new shared` on a stdlib handle class (i64 handle can't be refcounted)
    E0032, // Inheritance cycle — a class's `extends` chain reaches itself
    E0033, // Multiple base classes in a `:` supertype list (single inheritance only)
    E0034, // Plain `new T(...)` (owned, no refcount header) assigned/returned into a `Shared<T>` slot
    // E0035 is unused: a dependency's `pub` global is exportable, so a
    // `use dep::NAME` binds it and a non-`pub` one reads as private like any
    // other item. Reserved, not reused — a code that once meant something else
    // is a code two compiler versions disagree about.
    E0036, // Cross-crate item does not exist in the named dependency
    E0037, // Signed and unsigned integers mixed in one operation
    E0038, // Unary `-` applied to an unsigned integer
    E0039, // `Shared::wrap` / `Shared::try_unwrap` on a payload that is not a class
    E0040, // `super(...)` in a class that declares no base class
    E0041, // `super(...)` where no class up the base chain declares a constructor

    // E0280 (own<T> consumed twice, counter-based) is superseded by
    // the branch-aware flow tracker E0501, the live spelling. The
    // E0280 slot is not reused.
    E0281, // mut<T> parameter declared but never mutated
    E0282, // Refcount operation on non-refcounted type
    /// A read-only `self` receiver is mutated: a field write, or a call
    /// to a `mut self` / `own self` method, through a receiver declared
    /// `self` (not `mut self`). Raised by
    /// `hir_checks::ownership::receiver_mut`.
    E0283,
    /// `@vectorize(width: N)` requests a lane width the machine
    /// running the compiler cannot execute (`N` exceeds the host
    /// CPU's maximum lane count, which is the cap sema validates
    /// against whatever `--target` says). Raised by
    /// `vectorize_width_unsupported` in `error::msg::simd`. Also raised for a
    /// `@vectorize` on a `for … of` over an iteration protocol, which is a
    /// `while` no vector directive applies to
    /// (`vectorize_on_iteration_protocol`).
    E0292,
    // ── Bounds checking.
    /// Index proven out of bounds (literal or static range overflows).
    E0293,
    /// Index proven negative.
    E0294,
    /// A `@target(…)` predicate that cannot be read: an axis the
    /// compiler has no name for, a value that axis does not have, a
    /// positional argument, or a `feature` gate, which is refused until
    /// a declaration can be checked against the manifest that declares
    /// the feature. Raised by `hir_builder::passes::target_filter`.
    E0757,
    /// A class declares a `static fn` and an instance method under one
    /// name, both taking the same number of arguments the caller writes.
    /// Neither call form can then reach the static: `C::m(args)` desugars
    /// to `(new C()).m(args)`, and `c.m(args)` names the instance one
    /// outright — so the static body is unreachable code. An overload of a
    /// different arity is unaffected, and remains the way to offer both.
    /// Raised by `hir_builder::type_def::class_methods`.
    E0758,
    /// `Template::method(…)` on a class that declares type parameters and
    /// was given none. Only an instantiation carries a body — the template's
    /// own methods are never emitted — so the call would name a symbol
    /// nothing defines, which LLVM refuses at verification rather than at a
    /// span. Raised by
    /// `hir_builder::expr::dispatch::calls::static_call`.
    E0759,
    /// A `struct` field's `= <expr>` default reads something the expression
    /// alone does not settle — a name, a call, an aggregate the site would
    /// have to build. A struct default is lowered at **each literal's site**,
    /// so a default naming `g` takes whatever `g` means there: a local of
    /// that name in one function and a module binding in another, with the
    /// declaration saying neither. A class field is unaffected — its default
    /// is lowered in the constructor, which is one place. Raised by
    /// `hir_builder::type_def::field_default`.
    E0760,
    /// `a == b` where an operand is an **aggregate** — a `struct`, a tuple, a
    /// fixed-size array, a SIMD vector — or a `T | null` over one compared
    /// against anything but the bare `null` literal.
    ///
    /// Equality lowers to a comparison of two words: a numeric compare, a
    /// pointer identity, a string's contents, or an enum's tag. An aggregate
    /// is none of those, and there is no structural comparison to fall back
    /// on — one would have to decide, per type, what "equal" means for a
    /// field the author never said was part of the identity. Sema accepted
    /// the pair (the two types *are* compatible) and the aggregate reached
    /// the scalar core, where the internal invariant fired: an internal error
    /// where the user should read a diagnostic. Compare the parts that
    /// matter, or give a class `@derive(Eq)` and call `equals`. Raised by
    /// `hir_checks::aggregate_equality`.
    E0761,
    /// An allocation whose element count is a compile-time constant that
    /// cannot describe a buffer: negative, or a count whose
    /// `header + count * sizeof(elem)` total leaves `u64`.
    ///
    /// The count is the one number the whole allocation rests on, and both
    /// shapes it refuses end in the same place — a request the allocator
    /// cannot honour, reached through a size the compiler computed rather
    /// than observed. A negative count is widened to `i64` and read as an
    /// unsigned byte count, so `-1` becomes the largest `u64` there is and
    /// `count * sizeof(elem)` overflows; a positive count large enough to
    /// overflow the total under-allocates a buffer whose header still
    /// records the full count, so every indexed write past the wrap runs
    /// outside the allocation. Raised by
    /// `hir_checks::allocation_count`.
    E0762,
    /// A word-access intrinsic (`getU32BE`, `setU16LE`, …) whose buffer is not
    /// a byte-array place: an element other than `u8` / `i8`, a type with no
    /// length, or an expression that is not a variable or field. The guard
    /// reads the buffer's length and the access its address, so both must name
    /// one buffer without evaluating anything twice. Raised by
    /// `hir_builder::expr::dispatch::calls::word_access`.
    E0763,
    /// A native binding to a symbol the runtime catalogue declares, whose
    /// arity, a parameter or its return contradicts the catalogue's row.
    /// Raised by `hir_checks::catalogued_import`.
    E0764,
    /// A field of `self` handed to a new owner — an `own` parameter, a
    /// consuming callee, a store into another object — while `self` keeps it,
    /// so both release it. Raised by `hir_checks::ownership::receiver_move`.
    E0765,
    /// A `Shared<T[]>` the shared tier cannot hold: wrapping an array that is
    /// not allocated at the call, an element type that owns something, or a
    /// transition (`try_unwrap`) that copies a class payload. Raised by
    /// `hir_builder::expr::dispatch::calls::shared_call`.
    E0766,
    /// An `async fn` body calls an ordinary function whose frame suspends,
    /// directly or through a call of its own.
    ///
    /// The callee's frame and the caller's machine would share one stack with
    /// no suspend point between them — the shapes E0721 / E0722 refuse
    /// inline, reached through a call. Raised by `hir_checks::async_check`.
    E0767,
    // E0768 is reserved: no variant carries it, so the slot is not reused.
    /// A task borrows a local its launching function keeps — the launch could
    /// not take the value over — and the task's handle leaves that function:
    /// returned, stored outside its locals, put in a struct, or handed to a
    /// callee that keeps it. Whoever awaits the handle does so after the
    /// function that owns the value is gone, while the task may still read it.
    /// Raised by `hir_checks::async_check`.
    E0769,
    /// A `synchronized` block's operand is not a reference to an object. The
    /// monitor is keyed on the **address** the operand evaluates to, so an
    /// operand that is not a reference names no address to key it on, and a
    /// block taken on a temporary slot the value is spilled into would exclude
    /// nothing while looking like it does.
    /// Raised by the `synchronized` lowering.
    E0770,
    /// An `impl Self { … }` block on a trait that does not declare exactly one
    /// method. A branch is `Type => body` and names no method, so it can only
    /// stand for the single method of a one-method trait; on any other trait
    /// the table would be dropped without a word.
    /// Raised by `hir_builder::passes::lower_decls`.
    E0771,
    // E0295 (unprovable index) is unused: sema's `range_check` accepts
    // silently when the bound can't be proven. The slot is reserved
    // for an opt-in strict-mode bounds check.
    // ── Flow-sensitive ownership diagnostics.
    /// `own<T>` consumed multiple times along a control-flow path.
    /// Refines E0280 with branch-awareness.
    E0501,
    /// A field's value handed to a new owner while the object it was read
    /// out of still releases that field at teardown — two owners of one
    /// allocation, released twice. Points at the transfer, which is where the
    /// value left; a read of the vacated field afterwards is E0501.
    E0502,
    /// `own<T>` argument transferred from a binding the caller only
    /// borrowed. The caller can't move what it doesn't own.
    E0504,
    /// Conditional consume: one branch consumed the binding, another
    /// reached past it without consuming, and a later read merges
    /// them into a `MaybeConsumed` state.
    E0505,
    /// Use after free — a binding read after `free(x)` has dropped it.
    E0506,
    /// `spawn fn(&local, …)` — argument captures the address of a
    /// caller-local. The spawned task can outlive the caller's
    /// stack frame, so the borrow would dangle.
    E0509,
    /// Double-await on the same handle — a `Future<T>` handle is a one-shot
    /// consumable, drained on the first await.
    E0510,
    /// A local of a `Closeable`-implementing class went out of scope
    /// without a visible `close()` call. The runtime resource (file
    /// descriptor, socket, mutex guard, …) would leak.
    E0511,
    /// Reserved slot — no factory mints it. `malloc<T>(n)` over a
    /// refcount- or destructor-bearing element type compiles safely:
    /// the cleanup pass emits the matching per-element walk through
    /// `HirStmtKind::FreeArray`, so no diagnostic is needed.
    E0512,
    /// A `borrowed` / `mut` reference binding escapes the owner that
    /// lent it — returned from the function, or stored into a field.
    /// A borrow is a second-class reference: only `own` / `Shared<T>`
    /// may outlive the call. Closes the dangling-borrow hole without
    /// region inference (the receiver `self` is exempt — returning
    /// `self` for method chaining is sound, the caller owns it).
    E0513,
    /// `free(p)` where `p` is a parameter the callee only borrowed.
    /// Releasing a buffer the caller still owns is a double free: the
    /// caller's own teardown runs on the same block. Only an `own`
    /// parameter carries the right to release, and only because the
    /// transfer is what stops the caller's teardown from emitting.
    E0514,
    /// `for … of <expr>` iterable is none of a `Range<T>`, an array, or a
    /// class that declares an iteration protocol (`hasNext` / `next`, or
    /// `nextSlot` / `elementAt`).
    E0517,
    /// `for … of` over a `Range<T>` whose element type `T` is not an
    /// integer (e.g. a floating-point range `0.0..2.0`). The loop
    /// induction steps by 1 and is carried in an integer register, so a
    /// non-integer range element has no valid lowering — sema rejects it
    /// here instead of letting codegen panic on `into_int_value`.
    E0518,
    // ── Generics / traits / monomorphization (E0601) ─────────────────────────
    /// A trait bound `<T: Trait>` is not satisfied by the concrete type
    /// supplied at the call site (`save(socket)` where `Socket` is not
    /// `Serialize`). The diagnostic points at the argument, not the
    /// generic definition — the "diagnostics at the call site" model.
    E0601,
    /// A `match type` arm marked `unsupported "msg"` is selected — either by a
    /// concrete scrutinee or at a generic instantiation. Raised in sema so the
    /// residual `Error` node never reaches codegen (the end-to-end application
    /// of CONV-001).
    E0602,
    /// A generic free function call cannot infer a type parameter from its
    /// arguments — the parameter appears only in the return type
    /// (`fn make<T>() : T`) or in no inferable position, so there is nothing
    /// to monomorphise against. Supply the type argument explicitly with a
    /// turbofish call `f<Type>(…)`.
    E0603,
    /// A generic collection (`ArrayList<T>` / `HashMap<K, V>`, reconstructed
    /// from a carried Axle body) is instantiated with an owned / heap class
    /// element that carries a destructor. The per-element cleanup of a
    /// carried-body collection is frozen to `ArrayElementCleanup::None`, so the
    /// owned elements leak when the collection is dropped. Rejected at the
    /// instantiation site until per-element cleanup is reclassified.
    E0604,
    /// A trait with no implementors anywhere in the program is used as a value
    /// type (parameter / field / return / local). Trait dispatch selects the
    /// concrete body by the receiver's runtime `__type_id`; with no dispatch
    /// row in `trait_dispatch_rows` / `impl_self_methods` / `trait_box_rows` the call
    /// has nothing to land on and codegen would ICE. Rejected in sema.
    E0605,
    /// A class satisfies a trait bound `<T: Trait>` only through *structural*
    /// conformance (its method shapes match) yet leans on a trait *default* for
    /// at least one method it omits, without ever declaring `implements Trait`.
    /// The default body is grafted only for an explicit implementor, so the
    /// structural class gets no `(Trait, class)` vtable row and a bounded call
    /// lowered to `HirCallTarget::TraitMethod` would hit the dispatch default
    /// arm and abort at runtime. Rejected at the bound: declare `implements`.
    E0606,
    /// A non-generic free function is called with explicit type arguments
    /// (`f<i32>()` where `f` declares no type parameters). The turbofish form
    /// is only meaningful for a generic function, so the type arguments have
    /// nothing to bind. Rejected at the call site.
    E0608,
    /// A throwable class (`extends Exception`, directly or transitively)
    /// implements a trait. Throwable classes are dispatched by name +
    /// `subclass_closure` and carry their `__type_id` RTTI tag in a
    /// *trailing* slot (the fixed `ExceptionPayload` ABI), whereas trait
    /// dispatch reads the tag from the *leading* header slot — so a
    /// throwable trait-implementor would have its first user field read as
    /// the type tag and miscompile. Rejected here in sema.
    E0609,
    /// A stdlib **handle** class implements a trait. A handle class's
    /// instances are `i64` registry indices — the native side owns the object
    /// and the Axle value *is* the index — so there is no header to read a
    /// `__type_id` from, and trait dispatch selects the concrete body by
    /// loading exactly that tag from the receiver pointer. The two receiver
    /// conventions cannot meet on one method: the declaration lowers its
    /// receiver to `i64` and the call site passes a pointer. Rejected here
    /// rather than in the LLVM verifier, which reports it as a parameter-type
    /// mismatch on a mangled symbol.
    E0610,
    /// Lambda / closure not yet implemented — sema rejects with a
    /// span before codegen sees the expression.
    E0700,
    /// Async block at expression position not yet implemented.
    /// `spawn f(...)` and `await t` are supported; `async {
    /// … }` blocks are not.
    E0701,
    /// Nested type declaration (`class` / `struct` / `trait`
    /// inside a function body) not yet implemented — only nested
    /// `fn` is lifted to a top-level item today.
    E0705,
    /// Raw-pointer operation outside an `unsafe { … }` block —
    /// dereference of a `ptr<T>`, or a `i64 ↔ ptr<T>` cast. Confines
    /// the unchecked surface so it is grep-exhaustive in `unsafe`.
    E0707,
    /// `getUnchecked` / `setUnchecked` (a bounds-guard-skipping array
    /// access) used outside an `unsafe { … }` block. Keeps the
    /// unchecked-index surface confined to `unsafe`, like E0707.
    E0708,
    /// A trait-typed field (`source : Trait`, incl. `own` / `shared`
    /// spellings) whose trait has a genuine (non-box) class implementer.
    /// The field storage lowers to a plain object pointer, but the field's
    /// ownership qualifier is dropped in lowering (the parser collapses
    /// `own` / `shared` onto a `StructField.is_shared` bool sema never
    /// consults), so a class object stored in it would leak — an `own`
    /// field is never freed, a `shared` one never refcount-balanced. A
    /// boxed value (a primitive / `struct` / `enum` coerced into the trait)
    /// is memory-safe and left to compile; only the class case is
    /// rejected, before the silent leak ships. Raised by
    /// `hir_checks::trait_field_gate`; partitioned against E0605 (a trait
    /// with no implementor at all in a value position).
    E0709,
    /// `spawn` cannot schedule a `#[axle_native]` function — the
    /// Rust-side ABI does not match the spawn thunk's argument
    /// unpack.
    E0710,
    /// `spawn` cannot schedule a method on a stdlib handle class
    /// (the receiver is the class's `i64` registry handle, not an object
    /// pointer).
    E0711,
    /// `spawn new T(...)` is not supported when `T` is a stdlib
    /// handle class — its constructor answers an `i64` registry handle,
    /// which the spawn thunk's constructor sequence does not build.
    E0712,
    /// `spawn` requires a direct function / method call or
    /// `new ClassName(...)`. Constructor / builtin / lambda / import
    /// targets are not lowered.
    E0713,
    // ── SIMD vector method dispatch (E0714 .. E0718) ─────────────────────────
    /// `f32x8.frobnicate()` — method name not in the SIMD builtin
    /// table for the given vector type.
    E0714,
    /// `f32x8.fma(a, b)` — wrong number of arguments for a SIMD
    /// vector builtin.
    E0715,
    /// `f32x8.fma(i32, f32x8, f32x8)` — argument type doesn't match
    /// the SIMD builtin's expected signature.
    E0716,
    /// `f32x8(1.0, 2.0)` — literal-list constructor lane count
    /// doesn't match the vector type's `lanes`.
    E0717,
    /// `i32x4.fma(a, b, c)` — FMA / float-only op invoked on an
    /// integer-lane vector. (Promotes the codegen-side
    /// `SIMD_FMA_INTEGER_VECTOR` `internal_err` to a sema-time
    /// diagnostic.)
    E0718,
    /// Wrong consumption verb for the handle: `await` on a `Thread`, or
    /// `.join()` on a `Future<T>` — the compile-time half of the runtime's
    /// `IllegalStateException` on either mismatch.
    E0719,
    /// A top-level global (`const` / `let`) lacks a constant initializer,
    /// or its initializer is not a constant expression. Top-level
    /// constants must be initialised by a literal (optionally negated).
    E0720,
    // ── async state-machine structural gates (E0721 .. E0726) ────────────────
    /// `await` inside a loop in an `async fn` body — the flat
    /// loop+dispatch machine cannot re-enter a structured loop.
    E0721,
    /// `await` inside `defer` / `try` / `synchronized` in an
    /// `async fn` body — the protected scope would fire at every
    /// suspension.
    E0722,
    /// `async fn main` — the entry point cannot be a coroutine.
    E0723,
    /// Reserved and never emitted: `spawn` of an `async fn` is supported (the
    /// thunk drives the coroutine on the task's stack). Kept so the id is not
    /// reused; `async_check`'s test asserts it does not fire.
    E0724,
    /// Arena allocation in an `async fn` body — the arena resets at
    /// every exit and a suspension is an exit.
    E0725,
    /// `async fn` without a suspension point — a one-state machine
    /// is a plain function paying coroutine overhead for nothing.
    E0726,
    E0727, // retired — was: `movemask` over more than 32 lanes; the mask word widens to `i64`
    /// `await` on a non-`Future` operand — `await` peels `Future<T>`
    /// only, so awaiting an already-resolved value (e.g. the result of
    /// `fut.timeout(ms)`) or any non-awaitable would emit a coroutine
    /// resume over a value with no future handle.
    E0728,
    /// `spawn` / `await` of a value whose result type cannot ride the
    /// uniform `i64` handle ABI — the spawn thunk widens the
    /// target's return to `i64` and `await` narrows it back, so a SIMD
    /// vector, function value, range, nullable, nested `Future` or
    /// unresolved type parameter would have no defined round-trip
    /// (`HirType::is_handle_portable` is the list). Gated in sema so codegen
    /// never has to reject the type with an internal error.
    E0729,
    /// A lambda parameter's type cannot be inferred: it is untyped and the
    /// lambda is not in a position that supplies an expected function type
    /// (a call argument against a `(T, T) => …` slot, or a typed `let`).
    /// Distinct from the capturing-closure rejection (E0700). Hint: annotate
    /// the parameters, or use the lambda where its function type is known.
    E0730,
    /// A lambda captures an owning / non-scalar value by value (Stage 1
    /// captures only by-value scalars). Hint: pass it as a parameter.
    E0731,
    /// Reserved (retired). Held against a lambda capturing a `Shared<T>`
    /// value; such a capture is co-owned into the closure environment (its
    /// refcount balanced by escape / drop-insertion), so no diagnostic
    /// fires. The wire slot is kept stable.
    E0732,
    /// An assignment writes to a captured variable — captures are by value,
    /// so the write would not be visible outside the lambda.
    E0733,
    /// A capturing closure flows into `spawn` or is held live across
    /// `await` — its environment could outlive the creating frame.
    E0734,
    /// A `...expr` spread element appears outside an array literal (not an
    /// element of `[ … ]`, a `+` operand, or a `.concat` argument). Hint:
    /// wrap it in `[ … ]`, or drop the `...`.
    E0735,
    /// A spread / `+` / `.concat` operand is not an array `T[]`. Hint:
    /// spread only applies to arrays.
    E0736,
    /// An array spread / concat would copy elements whose type owns a
    /// resource (a class with a destructor or an owned heap field), so a
    /// copy would create two owners → double free. Hint: wrap the elements
    /// in `Shared<…>`.
    E0737,
    /// `Async::all(x)` / `await all x` where `x` is not a `Future<T>[]` (not
    /// an array, or an array of a non-`Future` element type). Hint: the
    /// operand must be an array of futures.
    E0738,
    /// `Async::all` called with the wrong number of arguments — it takes
    /// exactly one (the futures array). Hint: call it as `Async::all(futures)`.
    E0739,
    /// A constructor may leave a non-nullable heap field (`Shared<T>` /
    /// `Weak<T>` / owned object / array / string) unassigned on a path that
    /// completes construction — the field is then zero-initialised to null,
    /// violating its non-null type and segfaulting on teardown. Hint: assign
    /// it on every branch before the constructor returns.
    E0740,
    /// `ClassName { field: value, ... }` brace-initialisation applied to a
    /// class (or exception): a class carries a runtime type tag and a
    /// constructor that brace-init cannot populate, so the object would lower
    /// to a tag-0 by-value aggregate (breaking `is` / trait dispatch) with any
    /// omitted non-nullable pointer field left null. Hint: build it with
    /// `new ClassName(...)`; brace-init is for plain `struct` value types.
    E0741,
    /// A class declares a base whose field layout could not be resolved, so
    /// the derived class cannot be laid out: composing without the base
    /// shifts every own field down by the number of inherited ones, and
    /// codegen transcribes those offsets into GEPs with no diagnostic. Hint:
    /// declare or import the base before the class that extends it, and keep
    /// the inheritance chain within the depth limit.
    E0742,
    /// `Name { … }` omits one or more of the struct's fields. A brace literal
    /// is the whole value, and codegen writes only the slots the literal
    /// names: an omitted field keeps whatever the slot was zero-initialised
    /// to, which reads as `0` for a scalar and as **null** for a `string`,
    /// an array, or an object reference — a non-nullable type holding null,
    /// which faults on the first read. Hint: supply every field, or declare
    /// the optional ones `T | null`.
    E0743,
    /// `Name { f: a, f: b }` names the same field twice. Both writes reach
    /// the same slot, so one of the two values is silently discarded and
    /// which one depends on emission order rather than on anything the
    /// source says. Hint: keep the intended value and delete the other.
    E0744,
    /// An argument name (`f(width: 3)`) written at a call whose declared
    /// parameters are not reachable from that site, so the name has nothing
    /// to be checked against. Reaching the general expression lowering means
    /// exactly that — a name is never silently dropped, because dropping it
    /// would leave a wrong label reading as correct. Hint: pass the value
    /// positionally.
    E0745,
    /// A **class** field declaring a default (`n : i32 = 5;`). A class is
    /// built by its constructor, which is the thing that would have to run the
    /// initialiser; nothing else does, so the value would be written nowhere
    /// and the field would silently start at zero. A `struct` field may carry
    /// one, because a struct is built by a literal and the default is what the
    /// literal uses when it omits the field. Hint: assign it in the
    /// constructor.
    E0746, // retired — was: a class field declaring a default; the default now
    // runs as the constructor's prologue
    /// `Name { … , ..base }` where `base` is not a `Name`. The spread reads
    /// each unsupplied field out of the base **by index**, so a base of another
    /// type reads whatever sits at that offset — or past the end of a smaller
    /// one. Refused rather than coerced: there is no meaningful correspondence
    /// between two structs' slots. Hint: spread a value of the same struct.
    E0747,
    /// A function value cannot become a C function pointer. A thin pointer
    /// is one word invoked with exactly the declared parameters, and three
    /// unrelated properties make that impossible: the function captures
    /// (there is an environment and nowhere to put it), it can throw (the
    /// unwind would cross a frame the foreign caller owns), or it is
    /// `async` (the body is a state machine, not something a caller can
    /// invoke and wait on). One code, three messages — the fix differs.
    E0748,
    /// A field of an `extern "C"` record has a type the other side cannot
    /// read. The marker promises a layout C computes offsets into, and a
    /// `string` (a runtime-managed `{ ptr, len }` pair), a class reference,
    /// a `Shared<T>` handle or a trait object is not a shape C has a
    /// declaration for. Refused rather than laid out, because the offsets
    /// would be honest and the *contents* at them would not.
    E0749,
    /// An `extern "C" class` that something inherits from. A class with a
    /// subclass earns the leading `__type_id` RTTI word, which shifts every
    /// field after it — so the promise the marker made would be broken by a
    /// declaration written elsewhere in the program. Hint: make it a
    /// `struct`, or drop the inheritance.
    E0750,
    /// `@layout(packed)` on a record carrying no `extern "<abi>"` marker. Padding is
    /// only observable to something outside the program reading the bytes,
    /// and without the marker nothing outside is promised anything — so the
    /// annotation would cost density for no audience.
    E0751,
    /// An exported `extern "C" fn` names a type the other side has no
    /// declaration for, in a parameter or in its return. The symbol is
    /// meant to be called from outside this program, and a `string` (the
    /// runtime's `{ ptr, len }` pair), a class reference, a `Shared<T>`
    /// handle or a trait object is a value only the Axle runtime can
    /// interpret. Refused at the declaration, which is the only place the
    /// author can still change it.
    E0753,
    /// `sizeof<T>()` / `offsetof(T, f)` on a type whose layout is not
    /// promised. An ordinary type is packed by a heuristic that is free to
    /// improve, so its size and offsets are a decision, not a contract — and
    /// a number a program can write down has to be one the compiler is bound
    /// to keep. Hint: declare the type `extern "C"`.
    E0752,
    /// `let (a, b) = e;` where `e` is not a tuple. Destructuring reads a
    /// value's elements by position, and only a tuple has them — every
    /// other type answers by name, which is what field access is for.
    E0754,
    /// `let (a, b) = e;` where `e` has a different number of elements than
    /// there are names. Refused rather than filled or truncated: a name
    /// list shorter than the tuple silently drops a value the caller went
    /// to the trouble of returning, and one longer has nothing to bind.
    E0755,
    /// `use std::a::b::name;` where nothing under `std/a/b` exports `name`.
    ///
    /// The whole path is resolved, not just its leaf. Reading the leaf alone
    /// against a flat view of the library accepts a wrong path and a name
    /// that exists nowhere alike — the second reaching codegen as an internal
    /// error rather than a diagnostic. The cost of checking it is that every
    /// stdlib import states its longest legal spelling, which is the point: a
    /// path nobody can be wrong about is a path nobody shortens.
    E0756,
    /// `===` on a pair that is not two `string`s.
    ///
    /// The strict spelling exists to *state* that a comparison is by content,
    /// which only a `string` has: every other type compares by its word, its
    /// address or its tag. Refused rather than quietly falling back to `==`'s
    /// answer, because the fallback is exactly what the author wrote `===` to
    /// rule out.
    E0772,
    /// A `T[N](expr)` initialiser into an inline `T[N]` place, where `expr` is
    /// not a constant.
    ///
    /// The place holds its N elements itself, so its one shape is N copies of
    /// the fill — and repeating a value that reads or calls would run it N
    /// times where the author wrote it once. Refused rather than repeated or
    /// allocated.
    E0773,
    /// `new C(…)` (or `super(…)`) against a class that declares several
    /// constructors, where more than one accepts the arguments — resolved by
    /// arity then by argument types, an argument the compiler would widen
    /// reaches every candidate that accepts the wider type. Refused rather than
    /// picking one by declaration order, which would run a constructor the
    /// source never selected. Raised by `hir_builder::expr::mem::ctor_check`.
    E0774,
    /// `print` / `println` (or an `eprint` twin) of a value whose type has no
    /// rendering: a value-type `struct` / `enum`, a fixed-size array, a tuple,
    /// a function. Each reaches the typed `axle_printf_*` family, which knows
    /// only the scalar and pointer shapes; refused at the call rather than
    /// left to codegen, whose only answer is an internal error on a program
    /// sema accepted. Hint: print the fields, or print the result of a
    /// `toString()` method you define.
    E0775,
    /// A struct pattern (`Name { … }`) facing a scrutinee that is not a
    /// pointer — a value-type `struct`. The pattern reads each field through
    /// the scrutinee's address, so a value has nothing for it to read; refused
    /// rather than left to codegen, whose only answer is an internal error.
    /// Hint: read the fields directly.
    E0776,
    /// A derived constructor can complete without reaching any `super(...)`,
    /// and no ancestor it could name declares a zero-argument one. The object is
    /// allocated zeroed, so the inherited half keeps those zero bytes and every
    /// inherited field reads as `0` / `null` — silently. Hint: call `super(…)`
    /// on every completing path.
    E0777,
    /// Two top-level `extern "C" fn` declarations bind one **uncatalogued** C
    /// symbol — through `@link(symbol = …)` or their own name.
    ///
    /// Codegen shares one declaration between bindings that marshal alike and
    /// leaves a differing twin under a suffixed name (`@strlen.1`) — the
    /// mechanism that tells two stdlib method overloads sharing a mangled stem
    /// apart. For a program's own bindings that suffixed name resolves to
    /// nothing and the link fails naming a symbol no source wrote. The trigger
    /// is the second declaration, whatever its signature: pass 1 cannot tell
    /// which pairs marshal alike, so the rule errs towards refusing. A
    /// symbol in the `abi::runtime_fn` catalogue is exempt — it is declared from
    /// its row, once, however many bindings name it (E0764 judges a divergence).
    /// So is the whole stdlib build, whose overloads share a mangled stem by
    /// construction. Raised by `hir_builder::passes::native_symbol_collision`.
    E0778,
}

/// Defines both directions of the stable wire spelling from a single
/// variant list. `stable_id`'s `match` is exhaustive, so adding an
/// `ErrorCode` variant without listing it here is a compile error —
/// the spelling table can't silently fall out of sync with the enum.
macro_rules! error_code_wire {
    ($($code:ident),* $(,)?) => {
        impl ErrorCode {
            /// Stable wire spelling (`"E0001"`). Source of truth for
            /// encoding the code across the LSP boundary, decoupled from
            /// `Debug`/`Display` so a derive change can't shift it.
            pub fn stable_id(&self) -> &'static str {
                match self {
                    $(ErrorCode::$code => stringify!($code),)*
                }
            }

            /// Inverse of [`ErrorCode::stable_id`]: parse a wire spelling
            /// back into a code, or `None` if it names no known slot.
            pub fn from_stable_id(s: &str) -> Option<Self> {
                match s {
                    $(_ if s == stringify!($code) => Some(ErrorCode::$code),)*
                    _ => None,
                }
            }
        }
    };
}

error_code_wire!(
    E0001, E0002, E0003, E0004, E0005, E0006, E0008, E0009, E0010, E0011, E0012, E0013, E0014,
    E0015, E0016, E0017, E0018, E0019, E0021, E0022, E0023, E0024, E0025, E0026, E0027, E0028,
    E0029, E0030, E0031, E0032, E0033, E0034, E0036, E0037, E0038, E0039, E0040, E0041, E0281,
    E0282, E0283, E0292, E0293, E0294, E0501, E0502, E0504, E0505, E0506, E0509, E0510, E0511,
    E0512, E0513, E0514, E0517, E0518, E0601, E0602, E0603, E0604, E0605, E0606, E0608, E0609,
    E0610, E0700, E0701, E0705, E0707, E0708, E0709, E0710, E0711, E0712, E0713, E0714, E0715,
    E0716, E0717, E0718, E0719, E0720, E0721, E0722, E0723, E0724, E0725, E0726, E0727, E0728,
    E0729, E0730, E0731, E0732, E0733, E0734, E0735, E0736, E0737, E0738, E0739, E0740, E0741,
    E0742, E0743, E0744, E0745, E0746, E0747, E0748, E0749, E0750, E0751, E0752, E0753, E0754,
    E0755, E0756, E0757, E0758, E0759, E0760, E0761, E0762, E0763, E0764, E0765, E0766, E0767,
    E0769, E0770, E0771, E0772, E0773, E0774, E0775, E0776, E0777, E0778,
);

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}", self.stable_id())
    }
}

#[cfg(test)]
mod tests {
    use super::ErrorCode;

    // A representative spread across the families, including the most
    // recently allocated slots (E0031, E0292) and the async/spawn tail.
    const SAMPLE: &[ErrorCode] = &[
        ErrorCode::E0001,
        ErrorCode::E0022,
        ErrorCode::E0031,
        ErrorCode::E0292,
        ErrorCode::E0294,
        ErrorCode::E0501,
        ErrorCode::E0707,
        ErrorCode::E0719,
        ErrorCode::E0727,
    ];

    #[test]
    fn stable_id_round_trips_through_from_stable_id() {
        for &c in SAMPLE {
            assert_eq!(ErrorCode::from_stable_id(c.stable_id()), Some(c), "{c:?}");
        }
    }

    #[test]
    fn display_matches_stable_id() {
        for &c in SAMPLE {
            assert_eq!(c.to_string(), c.stable_id(), "{c:?}");
        }
    }

    #[test]
    fn unknown_wire_spelling_is_none() {
        assert_eq!(ErrorCode::from_stable_id("E9999"), None);
        assert_eq!(ErrorCode::from_stable_id("nonsense"), None);
        assert_eq!(ErrorCode::from_stable_id(""), None);
    }
}
