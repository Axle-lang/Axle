//! Invariants of the statement and expression forms that carry control:
//! `if`, loops, `match` and its patterns, compound assignment, `inc`/`dec`,
//! and the per-function scope stacks those constructs push and pop.
//!
//! Two kinds live here and read alike. Most are sema gates a program slipped
//! past — `f &= g`, a float for-of range, an ordered comparison on pointers —
//! where a diagnostic exists upstream and reaching codegen means it did not
//! run. The rest are kernel contract breaches: an `if` that returned without
//! closing its merge, an or-pattern with no branches, a scope stack popped one
//! time too many.
//!
//! Two of these constants are *runtime* panic text rather than a compiler
//! error — the non-exhaustive `match` and the trait-dispatch default arm. They
//! are emitted into the binary in place of LLVM `unreachable`, which is `ud2`
//! at `-O0` and undefined behaviour above it: a program that falls through
//! must say so, not miscompile.

/// `for (x of expr)` where `expr` is not a `Range<T>`. Sema's
/// `hir_checks::range_check` refuses every non-`Range` iterable with E0517
/// (and a non-integer range with E0518), so reaching codegen means the check
/// did not run. A `Range` is the only iterable the lowering knows how to step.
pub const FOR_OVER_NON_RANGE_LEAKED_PAST_SEMA: &str =
    "internal: for-of over a non-Range iterable reached codegen — sema's \
     `range_check` should have rejected it with E0517/E0518";

/// Both `if` engines leave the builder at the merge block, so reaching the seal
/// with the builder in no block means one of them returned without closing — a
/// kernel contract breach, not a shape a program can produce.
pub const IF_MERGE_NOT_POSITIONED: &str =
    "internal: lower_if reached its merge with the builder in no block";

/// A `Compound { op: Bit(_) }` reached codegen with a non-integer
/// operand after coercion to the result type — sema's `compound`
/// bitwise gate (mirror of `binary::bit::check`) should have rejected
/// `f &= g` / `b ^= c` upstream with E0001. Surfacing this as a typed
/// internal error keeps `apply_bit_op` from meeting a float where it
/// narrows its operand to an integer.
pub const COMPOUND_BIT_NON_INTEGER: &str =
    "compound bitwise op lowered a non-integer operand — sema's bitwise gate \
     should have rejected a float / bool compound bit";

/// A scalar-integer compound arith op (`+= -= *= /= %=` on an integer
/// result type) lowered an operand that is not an `IntValue` after
/// coercion. The `Vec` result type is routed to `arith_vector` before
/// this point, so a non-integer here means an unexpected LLVM shape;
/// surfacing it as a typed internal error keeps `apply_arith_op` from
/// meeting one where it narrows its operand to an integer.
pub const COMPOUND_ARITH_NON_INTEGER: &str =
    "compound arithmetic op lowered a non-integer operand on the integer path";

/// A scalar-float compound arith op lowered an operand that is not a
/// `FloatValue` after coercion. Mirrors [`COMPOUND_ARITH_NON_INTEGER`]
/// for the float path so `into_float_value()` never panics on an
/// unexpected LLVM shape.
pub const COMPOUND_ARITH_NON_FLOAT: &str =
    "compound arithmetic op lowered a non-float operand on the float path";

pub const INC_DEC_NON_NUMERIC: &str = "inc/dec on non-numeric lvalue";

pub const BREAK_OUTSIDE_LOOP: &str = "break outside loop";
pub const CONTINUE_OUTSIDE_LOOP: &str = "continue outside loop";
pub const NULL_COALESCE_LHS_NOT_PTR: &str =
    "?? lhs must lower to a pointer (sema must reject non-pointer lhs)";
pub const NULLABLE_TAGGED_NOT_STRUCT: &str = "tagged Nullable must lower to a { i1, T } struct";
pub const REPORTED_ARITH_LOWERS_AS_A_PAIR: &str =
    "an integer operation that reports its overflow lowers to a nullable pair, \
     never to a bare integer";
pub const REPORTED_ARITH_NEEDS_ADD_SUB_MUL: &str =
    "only an integer `+`, `-` or `*` reports its overflow; sema built another operator with that meaning";
pub const PROVEN_ARITH_CARRIES_NO_PROOF: &str =
    "an exact integer operation lowered as proven carries no range proof; a no-wrap flag on it would be poison";
pub const SATURATING_ARITH_NEEDS_ADD_SUB_MUL: &str =
    "only an integer `+`, `-` or `*` saturates; sema built another operator with that meaning";
pub const SATURATING_INTRINSIC_NO_VALUE: &str = "a saturating integer intrinsic returned no value";
pub const INTEGER_WIDTH_HAS_NO_KIND: &str =
    "an integer arithmetic operand has a width outside the language's integer kinds";
pub const RANGE_BINARY_NON_RANGE_TYPE: &str =
    "RangeBinary expression typed as non-Range — sema/codegen invariant broken";
pub const TAIL_RETURNS_NO_RESULT: &str = "tail_returns set but body has no result expression";

// Per-runtime-call "returned void where a basic value was expected"
// invariants are emitted through `runtime_basic_call_returned_void(symbol)`
// (see `error::msg::runtime`), keyed by the runtime symbol name.

pub const RANGE_STRUCT_LOAD_FAILED: &str = "Range struct load failed";

pub const DO_WHILE_NO_CONDITION: &str = "do-while requires a condition expression";
pub const MEMSET_IDIOM_UNSIZED: &str = "memset idiom: element type has no static size";
pub const MEMCPY_IDIOM_UNSIZED: &str = "memcpy idiom: element type has no static size";
pub const ARRAY_COPY_NON_INDEXABLE_RECEIVER: &str =
    "ArrayCopy: dst or src is not an indexable buffer — sema's transforms::array_idioms must guarantee this before synthesising the variant";
pub const ARRAY_MOVE_NON_POINTER_RECEIVER: &str =
    "ArrayMove: dst or src is not pointer-like — sema's transforms::array_idioms must guarantee this before synthesising the variant";
pub const MEMMOVE_IDIOM_UNSIZED: &str = "memmove idiom: element type has no static size";
pub const FOR_OF_RANGE_NO_INSERT_BLOCK: &str = "for_of_range: no insert block";
pub const FOR_OF_RANGE_DESTRUCTURE_UNSUPPORTED: &str =
    "destructuring for-of over Range is not supported";
pub const FOR_OF_RANGE_NOT_RANGEBINARY: &str = "for_of_range iterable is not a RangeBinary";
pub const FOR_OF_RANGE_INDUCTION_UNBOUND: &str =
    "for_of_range: induction local must be bound when lowering the loop exit";
pub const FOR_OF_RANGE_ELEM_NOT_INTEGER: &str =
    "for_of_range: range element type is not an integer — sema's hir_checks::range_check (E0518) must reject a floating-point for-of range before codegen";

// The `abs` builtin (`hir_codegen::builtins`): sema's `transforms::abs_idiom`
// synthesises `Call(Builtin(abs), [Mod])` from `let v = e % c; if v < 0 { v = -v; }`,
// which codegen routes to `@llvm.abs.iN`; these fire only on rewriter misses.

pub const SREM_ABS_UNSUPPORTED_TY: &str = "abs builtin: unsupported integer type";
pub const LLVM_ABS_NO_VALUE: &str = "@llvm.abs returned no value";

pub const STRUCT_PATTERN_SCRUTINEE_NOT_PTR: &str =
    "struct pattern scrutinee is not a pointer (sema must \
     have rejected the mismatch)";
pub const STRUCT_PATTERN_FIELD_TYPE_UNRESOLVED: &str =
    "struct pattern field has no resolved type (sema must \
     have rejected the shape)";
pub const NULL_PATTERN_SCRUTINEE_NOT_PTR: &str =
    "null pattern scrutinee is not a pointer (sema must have \
     rejected the non-pointer scrutinee)";

/// Panic message emitted at runtime when a `match` falls through every
/// arm — sema's exhaustiveness check is queued, so this surfaces a
/// real diagnostic instead of LLVM `unreachable` (which is `ud2` at
/// -O0 and `undef` at -O2+).
pub const NONEXHAUSTIVE_MATCH_PANIC: &str = "non-exhaustive match: scrutinee did not match any arm";

/// Runtime panic message for the trait-dispatch `switch` default arm.
/// Conformance (`hir_checks::trait_conformance`) makes the implementor
/// set exhaustive, so no `__type_id` outside it can reach the default;
/// should the `trait_dispatch_rows` table ever drift from the live class set,
/// this surfaces a diagnostic instead of LLVM `unreachable` UB.
pub const TRAIT_DISPATCH_NO_MATCH_PANIC: &str =
    "trait dispatch: receiver __type_id matched no implementor (vtable drift)";

/// Runtime panic message for the `Trait` teardown `switch` default arm.
/// Sema derives the arm set from `trait_impl_closure`, so a tag outside it
/// means the analysis and the emitted module disagree — a diagnostic rather
/// than LLVM `unreachable` UB.
pub const TRAIT_DROP_NO_MATCH_PANIC: &str =
    "trait teardown: object __type_id matched no implementor (implementer closure drift)";

/// A trait teardown reached codegen with no implementer at all: a `Trait`
/// value can only exist through one, so the class set is empty on a drift.
pub const TRAIT_DROP_NO_IMPLEMENTORS: &str =
    "trait teardown has no implementer (a dyn value cannot exist without one)";

/// `Or`-pattern emitted with zero branches — sema bug, would
/// otherwise compile to a match arm that never fires.
pub const MATCH_OR_EMPTY_BRANCHES: &str = "or-pattern emitted with zero branches (sema invariant)";

/// Pointer comparison reached `cmp_pointers` with an ordering
/// predicate (Less / Greater / …). Sema's `is_ordered` only accepts
/// numeric / char / unit; a pointer ordering escape is a sema bug.
pub const CMP_POINTERS_ORDERED_UNSUPPORTED: &str =
    "ordered comparison on pointers reached codegen — sema's \
     `is_ordered` should reject this";

/// A per-function scope stack on `ScopeStacks` was popped with no frame to
/// return — a scope removed one time too many. `stack` names the field and
/// `context` the lowering that closed it, so the diagnostic says both which
/// stack and where. A bare `Vec::pop` would answer a silent `None` instead,
/// leaving the imbalance to read downstream as a fact never established.
pub fn scope_stack_underflow(stack: &str, context: &str) -> String {
    format!(
        "scope stack `{stack}` underflowed while closing the {context}: a pop \
         found no frame — internal codegen invariant breach"
    )
}

/// The exit-release stack has no frame for the `try` scope an exception is
/// being routed into: the two stacks are pushed together, so one is out of step
/// with the other — an internal codegen invariant breach, never a user error.
pub const EXIT_RELEASE_STACK_OUT_OF_STEP: &str =
    "the exit-release stack has no frame for the open `try` scope — internal \
     codegen invariant breach";

/// A raising site carries one withheld level per `try` sema saw around it, and
/// codegen has a different number of `try` scopes open at that site. Replaying
/// the levels against the wrong scopes would release a local a handler still
/// reads, so the site is refused.
pub const EXIT_RELEASE_LEVELS_OUT_OF_STEP: &str =
    "a raising site's withheld levels do not match the open `try` scopes — internal \
     codegen invariant breach";

/// A catch clause reached codegen with no exception type to bind its variable
/// to — sema requires at least one member per clause.
pub const CATCH_CLAUSE_WITHOUT_TYPE: &str = "a catch clause has no exception type (sema invariant)";

/// A `try`'s layout holds fewer handler blocks than it has catch clauses — the
/// layout and the clause list are built together, so one is out of step.
pub fn catch_handler_block_missing(clause: usize) -> String {
    format!(
        "no handler block was laid out for catch clause {clause} — internal codegen \
         invariant breach"
    )
}

/// A function registered more exit releases than their id can number.
pub const EXIT_RELEASE_IDS_EXHAUSTED: &str =
    "a function registered more exit releases than their ids can name — internal \
     codegen invariant breach";

/// A `match` payload binder stamped as owning the scrutinee's payload, on a
/// scrutinee this lowering cannot address.
///
/// The stamp is only written for a scrutinee the sema pass proved is a local
/// declared in the body, so this is a drift between the stamp and the match
/// lowering — never a user program.
pub const MOVED_BINDER_SCRUTINEE_NOT_A_LOCAL: &str =
    "a `match` payload binder is stamped as owning the payload, but the scrutinee \
     names no addressable local — internal codegen invariant breach";
