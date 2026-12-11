//! Numeric error codes — one variant per live or wire-stable `Exxxx` slot.
//!
//! Each variant's doc is the first line of its catalogue row, which carries
//! the full condition.
//!
//! ## Slots with no variant (never reused)
//!
//! A number once shown to a user keeps its meaning or stays empty: two compiler
//! versions must not disagree about what a code says.
//!
//! - **Retired**: E0007, E0023, E0024, E0025, E0035, E0280, E0282, E0727, E0732, E0746.
//!   A `use dep::NAME` of a non-`pub` global binds and reads as private (E0028)
//!   like any item, so E0035 has no refusal left to carry; E0280 is superseded by the
//!   branch-aware flow tracker E0501; E0727 had nothing left to refuse once the
//!   `movemask` word widened to `i64`.
//! - **Reserved**: E0020, E0295 (an opt-in strict bounds check), E0503, E0507,
//!   E0508 (the refcount nodes it would count are inserted after the walk),
//!   E0607 (a future monomorphisation diagnostic), E0702, E0703, E0768.
//!
//! ## Reused slots
//!
//! - **E0010** — read of a local uninitialised on every path (`flow::definite_assignment`).
//! - **E0011** / **E0012** — an `@<name>` outside the closed annotation vocabulary,
//!   and an annotation on a site it does not concern (`pre_passes::annotation_check`).
//!
//! ## E0001 — generic catch-all
//!
//! E0001 stands for "type or shape mismatch" in many named factories
//! (`error::msg::*`); splitting it per shape would change what users observe.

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
    E0019, // Integer division by zero (literal RHS)
    E0021, // Unreachable code after a terminator
    E0022, // retired: instantiate abstract class
    E0026, // Class implements a trait but is missing one of its methods
    E0027, // Static member reached with `.` instead of `::`
    E0028, // Cross-crate item exists but is not `pub`
    E0029, // Class method signature does not match the trait contract
    E0030, // Method called through a trait is not in its contract
    E0031, // `share new` on a stdlib handle class (i64 handle can't be refcounted)
    E0032, // Inheritance cycle — a class's `extends` chain reaches itself
    E0033, // A class named in a `:` list, which holds the traits implemented; a base is `extends`
    E0034, // Plain `new T(...)` (owned, no refcount header) assigned/returned into a `Shared<T>` slot
    E0036, // Cross-crate item does not exist in the named dependency
    E0037, // Signed and unsigned integers mixed in one operation
    E0038, // Unary `-` applied to an unsigned integer
    E0039, // `share` / `unshare` on a payload that is not a class
    E0040, // `super(...)` in a class that declares no base class
    E0041, // `super(...)` where no class up the base chain declares a constructor
    E0281, // mut<T> parameter declared but never mutated
    /// A read-only `self` receiver is mutated: a field write, or a call to a `mut self` / `own
    /// self` method, through a receiver declared `self` (not `mut self`).
    /// Raised by `hir_checks::ownership::receiver_mut`.
    E0283,
    /// `@vectorize(width: N)` requests a lane width the machine running the compiler cannot execute
    /// (`N` exceeds the host CPU's maximum lane count, which is the cap sema validates against
    /// whatever `--target` says).
    /// Raised by `vectorize_width_unsupported` in `error::msg::simd`.
    E0292,
    // ── Bounds checking.
    /// Index proven out of bounds (literal or static range overflows).
    E0293,
    /// Index proven negative.
    E0294,
    /// A `@target(…)` predicate that cannot be read: an axis the compiler has
    /// no name for, a value that axis does not have, a positional argument, or
    /// a `feature` gate, which is refused until a declaration can be checked
    /// against the manifest that declares the feature. Raised by
    /// `hir_builder::pre_passes::target_filter`.
    E0757,
    /// A class declares a `static fn` and an instance method under one name, both taking the same
    /// number of arguments the caller writes.
    /// Raised by `hir_builder::type_def::class_methods`.
    E0758,
    /// `Template::method(…)` on a class that declares type parameters and was given none.
    /// Raised by `hir_builder::expr::dispatch::calls::static_call`.
    E0759,
    /// A `struct` field's `= <expr>` default reads something the expression
    /// alone does not settle — a name, a call, an aggregate the site would have
    /// to build. Raised by `hir_builder::type_def::field_default`.
    E0760,
    /// `a == b` where an operand is an **aggregate** — a `struct`, a tuple, a fixed-size array, a
    /// SIMD vector — or a `T | null` over one compared against anything but the bare `null`
    /// literal.
    /// Raised by `hir_checks::aggregate_equality`.
    E0761,
    /// An allocation whose element count is a compile-time constant that cannot describe a buffer:
    /// negative, or a count whose `header + count * sizeof(elem)` total leaves `u64`.
    /// Raised by `hir_checks::allocation_count`.
    E0762,
    /// A word-access intrinsic (`getU32BE`, `setU16LE`, …) whose buffer is not
    /// a byte-array place: an element other than `u8` / `i8`, a type with no
    /// length, or an expression that is not a variable or field. Raised by
    /// `hir_builder::expr::dispatch::calls::word_access`.
    E0763,
    /// A native binding to a symbol the runtime catalogue declares, whose arity, a parameter or its
    /// return contradicts the catalogue's row.
    /// Raised by `hir_checks::catalogued_import`.
    E0764,
    /// A field of `self` handed to a new owner — an `own` parameter, a consuming callee, a store
    /// into another object — while `self` keeps it, so both release it.
    /// Raised by `hir_checks::ownership::receiver_move`.
    E0765,
    /// A `Shared<T[]>` the shared tier cannot hold: wrapping an array that is not allocated at the
    /// call, an element type that owns something, or a transition (`try_unwrap`) that copies a
    /// class payload.
    /// Raised by `hir_builder::expr::dispatch::calls::shared_call`.
    E0766,
    /// An `async fn` body calls an ordinary function whose frame suspends, directly or through a
    /// call of its own.
    /// Raised by `hir_checks::async_check`.
    E0767,
    /// A task borrows a local its launching function keeps — the launch could
    /// not take the value over — and the task's handle leaves that function:
    /// returned, stored outside its locals, put in a struct, or handed to a
    /// callee that keeps it. Raised by `hir_checks::async_check`.
    E0769,
    /// A `synchronized` block's operand is not a reference to an object.
    E0770,
    // ── Flow-sensitive ownership diagnostics.
    /// `own<T>` consumed multiple times along a control-flow path.
    E0501,
    /// A field's value handed to a new owner while the object it was read out of still releases
    /// that field at teardown — two owners of one allocation, released twice.
    E0502,
    /// `own<T>` argument transferred from a binding the caller only borrowed.
    E0504,
    /// Conditional consume: one branch consumed the binding, another reached past it without
    /// consuming, and a later read merges them into a `MaybeConsumed` state.
    E0505,
    /// Use after free — a binding read after `drop x` has dropped it.
    E0506,
    /// `spawn fn(&local, …)` — argument captures the address of a caller-local.
    E0509,
    /// Double-await on the same handle — a `Future<T>` handle is a one-shot
    /// consumable, drained on the first await.
    E0510,
    /// A local of a `Closeable`-implementing class went out of scope without a visible `close()`
    /// call.
    E0511,
    /// Reserved: `new T[n]` over a refcounted or destructor-bearing element compiles safely
    /// through a per-element `FreeArray` walk, so no diagnostic is needed.
    E0512,
    /// A `borrowed` / `mut` reference binding escapes the owner that lent it — returned from the
    /// function, or stored into a field.
    E0513,
    /// `drop p` where `p` is a parameter the callee only borrowed.
    E0514,
    /// `for … of <expr>` iterable is none of a `Range<T>`, an array, or a class that declares an
    /// iteration protocol (`hasNext` / `next`, or `nextSlot` / `elementAt`).
    E0517,
    /// `for … of` over a `Range<T>` whose element type `T` is not an integer
    /// (e.g. a floating-point range `0.0..2.0`).
    E0518,
    /// `share x` where the function does not own `x` alone: a parameter it only borrows (`self`
    /// included), a local naming such a parameter's storage or held inside another binding, a
    /// field or an element. Also `unshare s` where `s` holds a reference something else
    /// releases: a parameter (`own` included), a field or an element.
    /// Raised by `hir_checks::ownership::flow`.
    E0521,
    // ── Generics / traits / monomorphization (E0601) ─────────────────────────
    /// A trait bound `<T: Trait>` is not satisfied by the concrete type supplied at the call site
    /// (`save(socket)` where `Socket` is not `Serialize`).
    E0601,
    /// A `match type` arm marked `unsupported "msg"` is selected — either by a concrete scrutinee
    /// or at a generic instantiation.
    E0602,
    /// A generic free function call cannot infer a type parameter from its arguments — the
    /// parameter appears only in the return type (`fn make<T>() : T`) or in no inferable position,
    /// so there is nothing to monomorphise against.
    E0603,
    /// A generic collection (`ArrayList<T>` / `HashMap<K, V>`, reconstructed from a carried Axle
    /// body) is instantiated with an owned / heap class element that carries a destructor.
    E0604,
    /// A trait with no implementors anywhere in the program is used as a value type (parameter /
    /// field / return / local).
    E0605,
    /// A class satisfies a trait bound `<T: Trait>` only through *structural* conformance (its
    /// method shapes match) yet leans on a trait *default* for at least one method it omits,
    /// without ever declaring `implements Trait`.
    E0606,
    /// A non-generic free function is called with explicit type arguments (`f<i32>()` where `f`
    /// declares no type parameters).
    E0608,
    /// A throwable class (`extends Exception`, directly or transitively) implements a trait.
    E0609,
    /// A stdlib **handle** class implements a trait.
    E0610,
    /// Lambda / closure not implemented — sema rejects with a span before codegen sees the
    /// expression.
    E0700,
    /// Async block at expression position not implemented.
    E0701,
    /// Nested type declaration (`class` / `struct` / `trait` inside a function body) not
    /// implemented — only nested `fn` is lifted to a top-level item.
    E0705,
    /// Raw-pointer operation outside an `unsafe { … }` block — dereference of a
    /// `ptr<T>`, or a `i64 ↔ ptr<T>` cast.
    E0707,
    /// `getUnchecked` / `setUnchecked` (a bounds-guard-skipping array access) used outside an
    /// `unsafe { … }` block.
    E0708,
    /// A trait-typed field whose trait has a genuine class implementer: the field's ownership
    /// qualifier is dropped in lowering, so a class object stored in it would leak.
    /// Raised by `hir_checks::trait_field_gate`; partitioned against E0605.
    E0709,
    /// `spawn` cannot schedule a `#[axle_native]` function — the Rust-side ABI does not match the
    /// spawn thunk's argument unpack.
    E0710,
    /// `spawn` cannot schedule a method on a stdlib handle class (the receiver is the class's `i64`
    /// registry handle, not an object pointer).
    E0711,
    /// `spawn new T(...)` is not supported when `T` is a stdlib handle class — its constructor
    /// answers an `i64` registry handle, which the spawn thunk's constructor sequence does not
    /// build.
    E0712,
    /// `spawn` requires a direct function / method call or `new ClassName(...)`.
    E0713,
    // ── SIMD vector method dispatch (E0714 .. E0718) ─────────────────────────
    /// `f32x8.frobnicate()` — method name not in the SIMD builtin table for the
    /// given vector type.
    E0714,
    /// `f32x8.fma(a, b)` — wrong number of arguments for a SIMD vector builtin.
    E0715,
    /// `f32x8.fma(i32, f32x8, f32x8)` — argument type doesn't match the SIMD builtin's expected
    /// signature.
    E0716,
    /// `f32x8(1.0, 2.0)` — literal-list constructor lane count doesn't match the vector type's
    /// `lanes`.
    E0717,
    /// `i32x4.fma(a, b, c)` — FMA / float-only op invoked on an integer-lane vector.
    E0718,
    /// Wrong consumption verb for the handle: `await` on a `Thread`, or `.join()` on a `Future<T>`
    /// — the compile-time half of the runtime's `IllegalStateException` on either mismatch.
    E0719,
    /// A top-level global (`const` / `let`) lacks a constant initializer, or its initializer is not
    /// a constant expression.
    E0720,
    // ── async state-machine structural gates (E0721 .. E0726) ────────────────
    /// `await` inside a loop in an `async fn` body — the flat loop+dispatch
    /// machine cannot re-enter a structured loop.
    E0721,
    /// `await` inside `defer` / `try` / `synchronized` in an `async fn` body —
    /// the protected scope would fire at every suspension.
    E0722,
    /// `async fn main` — the entry point cannot be a coroutine.
    E0723,
    /// Reserved and never emitted: `spawn` of an `async fn` is supported (the thunk drives the
    /// coroutine on the task's stack).
    E0724,
    /// Arena allocation in an `async fn` body — the arena resets at every exit
    /// and a suspension is an exit.
    E0725,
    /// `async fn` without a suspension point — a one-state machine is a plain function paying
    /// coroutine overhead for nothing.
    E0726,
    /// `await` on a non-`Future` operand — `await` peels `Future<T>` only, so
    /// awaiting an already-resolved value (e.g. the result of
    /// `fut.timeout(ms)`) or any non-awaitable would emit a coroutine resume
    /// over a value with no future handle.
    E0728,
    /// `spawn` / `await` of a value whose result type cannot ride the uniform `i64` handle ABI —
    /// the spawn thunk widens the target's return to `i64` and `await` narrows it back, so a SIMD
    /// vector, function value, range, nullable, nested `Future` or unresolved type parameter would
    /// have no defined round-trip (`HirType::is_handle_portable` is the list).
    E0729,
    /// A lambda parameter's type cannot be inferred: it is untyped and the lambda is not in a
    /// position that supplies an expected function type (a call argument against a `(T, T) => …`
    /// slot, or a typed `let`).
    E0730,
    /// A lambda captures an owning / non-scalar value by value (Stage 1 captures only by-value
    /// scalars).
    E0731,
    /// An assignment writes to a captured variable — captures are by value, so
    /// the write would not be visible outside the lambda.
    E0733,
    /// A capturing closure flows into `spawn` or is held live across `await` — its environment
    /// could outlive the creating frame.
    E0734,
    /// A `...expr` spread element appears outside an array literal (not an element of `[ … ]`, a
    /// `+` operand, or a `.concat` argument).
    E0735,
    /// A spread / `+` / `.concat` operand is not an array `T[]`.
    E0736,
    /// An array spread / concat would copy elements whose type owns a resource (a class with a
    /// destructor or an owned heap field), so a copy would create two owners → double free.
    E0737,
    /// `Async::all(x)` / `await all x` where `x` is not a `Future<T>[]` (not an array, or an array
    /// of a non-`Future` element type).
    E0738,
    /// `Async::all` called with the wrong number of arguments — it takes exactly one (the futures
    /// array).
    E0739,
    /// A constructor may leave a non-nullable heap field (`Shared<T>` / `Weak<T>` / owned object /
    /// array / string) unassigned on a path that completes construction — the field is then zero-
    /// initialised to null, violating its non-null type and segfaulting on teardown.
    E0740,
    /// `ClassName { field: value, ... }` brace-initialisation applied to a class (or exception): a
    /// class carries a runtime type tag and a constructor that brace-init cannot populate, so the
    /// object would lower to a tag-0 by-value aggregate (breaking `is` / trait dispatch) with any
    /// omitted non-nullable pointer field left null.
    E0741,
    /// A class declares a base whose field layout could not be resolved, so the derived class
    /// cannot be laid out: composing without the base shifts every own field down by the number of
    /// inherited ones, and codegen transcribes those offsets into GEPs with no diagnostic.
    E0742,
    /// `Name { … }` omits one or more of the struct's fields.
    E0743,
    /// `Name { f: a, f: b }` names the same field twice.
    E0744,
    /// An argument name (`f(width: 3)`) written at a call whose declared parameters are not
    /// reachable from that site, so the name has nothing to be checked against.
    E0745,
    /// `Name { … , ..base }` where `base` is not a `Name`.
    E0747,
    /// A function value cannot become a C function pointer.
    E0748,
    /// A field of an `extern "C"` record has a type the other side cannot read.
    E0749,
    /// An `extern "C" class` that something inherits from.
    E0750,
    /// `@layout(packed)` on a record carrying no `extern "<abi>"` marker.
    E0751,
    /// An exported `extern "C" fn` names a type the other side has no declaration for, in a
    /// parameter or in its return.
    E0753,
    /// `sizeof<T>()` / `offsetof(T, f)` on a type whose layout is not promised.
    E0752,
    /// `let (a, b) = e;` where `e` is not a tuple.
    E0754,
    /// `let (a, b) = e;` where `e` has a different number of elements than there are names.
    E0755,
    /// `use std::a::b::name;` where nothing under `std/a/b` exports `name`.
    E0756,
    /// `===` / `!==` on an operand that is a value, not a reference.
    E0772,
    /// A `T[N](expr)` initialiser into an inline `T[N]` place, where `expr` is not a constant.
    E0773,
    /// `new C(…)` (or `super(…)`) against a class that declares several
    /// constructors, where more than one accepts the arguments — resolved by
    /// arity then by argument types, an argument the compiler would widen
    /// reaches every candidate that accepts the wider type. Raised by
    /// `hir_builder::expr::mem::ctor_check`.
    E0774,
    /// `print` / `println` (or an `eprint` twin) of a value whose type has no rendering: a value-
    /// type `struct` / `enum`, a fixed-size array, a tuple, a function.
    E0775,
    /// A struct pattern (`Name { … }`) facing a scrutinee that is not a pointer — a value-type
    /// `struct`.
    E0776,
    /// A derived constructor can complete without reaching any `super(...)`, and no ancestor it
    /// could name declares a zero-argument one.
    E0777,
    /// Two top-level `extern "C" fn` declarations bind one **uncatalogued** C symbol — through
    /// `@link(symbol = …)` or their own name.
    /// Raised by `hir_builder::pre_passes::native_symbol_collision`.
    E0778,
    /// Retired: an impl block written inside a trait naming another trait. An impl
    /// block is written at module level, and the trait it names is the one it gives.
    E0779,
    /// An `impl` block giving a generic trait, or naming a trait with type arguments.
    E0780,
    /// An impl-block method names a method the trait contract does not declare.
    E0781,
    /// A required contract method has neither a method in the block nor a default body.
    E0782,
    /// One target is equipped by two blocks, or already satisfies the trait
    /// through its own `:` clause.
    E0783,
    /// An impl-block target is not a concrete receiver type, or is declared in the crate
    /// (which names its traits in its own header).
    E0784,
    /// One target and method are equipped by two different traits, leaving a
    /// bare `value.method()` unanswerable.
    E0785,
    /// One method is answered twice in one impl block.
    E0786,
    /// `new unzeroed T[n]` outside an `unsafe { … }` block: its slots are left unwritten.
    E0787,
    /// A method taking `own self` moves a field of `self` out — a `return` of it, directly or
    /// through a local — while the class runs a user-written `drop()`, which the move would skip.
    /// Raised by `hir_checks::ownership::receiver_move`.
    E0788,
    /// `share` of a `struct` or `enum` value: no pointer to move behind a refcount header.
    E0789,
    /// A float as the key of a hashing collection: `NaN != NaN`, so a stored key is never found.
    E0790,
    /// A carried-body collection of a nullable `struct` or `enum`: null and absent coincide.
    E0791,
    /// A function with a `mut` struct parameter, which takes the caller's value by address, named
    /// as a function value: a call through a value passes every argument by value.
    /// Raised by `hir_checks::unsupported_features`.
    E0792,
    /// A `mut` struct parameter of a function that has no caller storage to write: a
    /// constructor, an `async fn`, an `extern "C"` function, a lambda, or the target of a `spawn`.
    /// The body would write a copy. Raised by `hir_checks::ownership::mut_struct`.
    E0793,
    /// A struct that holds an array, an object or a `Shared<T>`, read whole into a second
    /// place with neither `copy` nor `own` written: the line would share the resource.
    E0794,
    /// A `copy`, `own` or `mut` where the gesture has no meaning: an operand with nothing to
    /// copy, hand over or write, an `own` of a struct's field or element, a temporary, or a
    /// gesture written for a parameter that does not claim it (a parameter that only reads, or
    /// that claims the other right).
    E0795,
    /// A `copy` of a struct holding a field nothing duplicates: an object whose class
    /// declares no `clone()`, a function value, a `Weak<T>`.
    E0796,
    /// A `mut` parameter of a number, a `bool`, a `char`, a `string` or an enum: nothing
    /// reaches the caller through it, so the marker promises a write that cannot happen.
    /// Raised by `hir_builder::function::lower_param`.
    E0797,
    /// A call that does not grant what its parameter claims: a `mut` parameter given a place
    /// without `mut`, or an `own` parameter given a place without `own`.
    /// Raised by `hir_builder::expr::mem::value_gestures::grants`.
    E0798,
    /// A `var` initialised from a place without `copy` (`var it = items[i];`) and then
    /// written in part — a field, an element, a `mut self` method, a `mut` grant: the write
    /// changes the copy, which the author may take for the place itself.
    /// Raised by `hir_builder::expr::access_grp::value_write`.
    E0799,
    /// An `impl` block giving a trait the crate does not declare (the orphan rule).
    E0800,
    /// A `fn Shape::v` naming no implemented trait that declares `v`.
    E0801,
    /// One plain member answering the same method of two implemented traits.
    E0802,
    /// A trait redeclaring an inherited method with another signature.
    E0803,
    /// A call reaching a library body that compares, hashes or orders a value with no word.
    E0804,
    /// A bounded integer type whose window holds no value (`i32<5..5>`).
    E0805,
    /// Two refusals share it: a bound of a bounded integer type outside the values of its base
    /// type, and a bound that is not an integer constant.
    E0806,
    /// A window written on a type that is not an integer (`f64<0..1>`).
    E0807,
    /// A constant stored into a bounded slot that lies outside its window.
    E0808,
    /// Two refusals share it: a bounded integer type written where no store checks it (a type
    /// argument, an element, a pointee, a function type's parameter), and a `++` / `--` or
    /// path-less compound assignment into a bounded slot, which no checked store can express.
    E0809,
    /// An integer intent method (`wrappingAdd`, `saturatingMul`, `checkedSub`, …) given an
    /// operand that is not the receiver's own integer type.
    E0810,
    /// An integer intent method called with the wrong number of arguments.
    E0811,
    // E0812–E0814 are skipped, not slots: the primitive-member family below keeps
    // its numbers.
    /// `T.from`, `T.clamp` or `T.exact` given an argument that is not a number.
    E0815,
    /// A member a primitive type does not have, or a primitive type written as a value.
    E0816,
    /// `T.from`, `T.clamp` or `T.exact` called with other than one argument.
    E0817,
    /// `T.from`, `T.clamp` or `T.exact` written on a type that is not an integer (or, for
    /// `from`, `char`).
    E0818,
    /// `T.exact` given a float.
    E0819,
    /// A value stored into a bounded slot that no guard proves inside its window.
    E0820,
    /// `as` written into a bounded integer type, which would skip the contract its
    /// window states.
    E0821,
    /// An `extern` function or an exported `extern "C"` function with a bounded
    /// parameter or result: a foreign caller is not checked against the window.
    E0822,
}

#[cfg(test)]
mod tests {
    use super::ErrorCode;

    // A representative spread across the families, including the late-numbered
    // slots (E0031, E0292) and the async/spawn tail.
    const SAMPLE: &[ErrorCode] = &[
        ErrorCode::E0001,
        ErrorCode::E0022,
        ErrorCode::E0031,
        ErrorCode::E0292,
        ErrorCode::E0294,
        ErrorCode::E0501,
        ErrorCode::E0707,
        ErrorCode::E0719,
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

    const SLOTS_WITHOUT_VARIANT: &[&str] = &["E0023", "E0024", "E0025", "E0282", "E0732", "E0746"];

    #[test]
    fn slots_retired_without_a_variant_have_no_wire_spelling() {
        for id in SLOTS_WITHOUT_VARIANT {
            assert_eq!(ErrorCode::from_stable_id(id), None, "{id}");
        }
    }

    #[test]
    fn unknown_wire_spelling_is_none() {
        assert_eq!(ErrorCode::from_stable_id("E9999"), None);
        assert_eq!(ErrorCode::from_stable_id("nonsense"), None);
        assert_eq!(ErrorCode::from_stable_id(""), None);
    }
}
