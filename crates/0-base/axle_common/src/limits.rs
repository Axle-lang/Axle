//! Shared numeric / structural limits used across compiler phases.
//!
//! Lives in L1 so sema and codegen can pin the same arbitrary bounds
//! (e.g. inheritance-chain depth) without duplicating literals.

use std::num::NonZeroU32;

use crate::IntKind;

/// `count` as a `NonZeroU32`; a zero fails the build where it is evaluated,
/// so a constant built through it needs no runtime check at its readers.
const fn non_zero(count: u32) -> NonZeroU32 {
    assert!(count != 0, "a limit declared non-zero is zero");
    // SAFETY: the assertion above settled `count != 0`, and it is evaluated at
    // compile time for every constant this builds.
    unsafe { NonZeroU32::new_unchecked(count) }
}

/// Depth limit for walking a class `base` chain before bailing on a
/// cyclic or malformed HIR. 64 is arbitrary-but-generous: no real
/// inheritance chain reaches it, and a poisoned HIR can't spin
/// forever.
///
/// Honoured by sema (`assignability::is_subclass_of`,
/// `checks::exception_check`) and by codegen (`expr::rtti` walk).
pub const MAX_INHERITANCE_DEPTH: usize = 64;

/// Hard cap on generic-instantiation recursion depth. A
/// self-referential generic like `class Bad<T> { x: Bad<Box<T>> }`
/// would otherwise recurse forever (each step adds a wrapper layer).
/// 64 levels is well past any realistic nesting (`HashMap<i32,
/// ArrayList<File>>` peaks at 3) and small enough to bound stack
/// growth. Honoured by sema's `hir_builder::stdlib_class::instantiate`
/// recursion guard.
pub const MAX_INSTANTIATE_DEPTH: u32 = 64;

/// Hard cap on the number of distinct terms the relational bounds analysis
/// (`hir_analyses::relational`) tracks per function. A difference-constraint
/// query walks the seeded edges, so the cost is bounded by the tracked-key
/// count; a term minted past this cap is simply untracked, which is
/// conservative (its accesses keep their bounds check). 64 is well past the
/// index/length/guard terms a real function's hot loop names, and small enough
/// that the per-function graph stays negligible against compile time.
pub const REL_MAX_KEYS: usize = 64;

/// How many composition steps a relational difference query may take —
/// `hi − x₁ ≤ c₁`, `x₁ − x₂ ≤ c₂`, … The designed chains are short: an index
/// guard (`i < n`), a length relation (`n ≤ a.length`), and the `≥ 0`
/// composition through κ0 are three real hops, so 4 leaves margin. A chain
/// longer than this is left unproven — conservative, and the reason the budget
/// can stay small: the query is `O(hops · E)` and runs at every stamp site.
pub const REL_MAX_HOPS: u32 = 4;

/// The most elements a stdlib container can report from its size accessor.
///
/// A container the stdlib implements keeps its elements in memory, so its count
/// cannot exceed the bytes its address space holds, and every target Axle
/// supports exposes at most 2^57 bytes of user address space. 2^62 is a ceiling
/// no real container reaches, and the product `2 * i + 1` over an index below it
/// cannot wrap an `i64`. It is a ceiling on the *count*, not on the accessor's
/// type: an `i64` accessor alone says only `i64::MAX`, which no scaled index can
/// stay under.
///
/// It applies to stdlib collections only: a class the stdlib declares, that keeps
/// its elements in an array field and answers through `size`. A user class may
/// return any counter from a method named `size`, and a stdlib class with an
/// integer getter (a seed, a clock) holds no elements; nothing in memory bounds
/// either.
pub const STDLIB_CONTAINER_SIZE_MAX: i64 = 1 << 62;

/// Composition steps allowed the one relational query that must reach a
/// **constant** rather than another term: the no-overflow gate on a product
/// (`hir_analyses::relational::invariant::consume::close_products`), which asks how large
/// its base can get by chaining out to κ0.
///
/// That chain is structurally longer than a bounds query's, because it runs the
/// whole way down the reasoning instead of stopping at the length term: a sift
/// index reaches its constant through `i ≤ smallest ≤ l < n < size ≤ recv.size()
/// ≤ i32::MAX`. Cutting it at [`REL_MAX_HOPS`] leaves the product unbounded and
/// the transfer contributes nothing — silently, and exactly on the shape it
/// exists for. Affordable at this budget because a product is rare (a handful of
/// assignments per function) where a bounds query runs at every access.
pub const REL_PRODUCT_CEILING_HOPS: u32 = 12;

/// Rounds of plain join iteration a relational solve runs **before** it starts
/// widening at loop headers, over and above the CFG's own node count.
///
/// Delayed widening exists so a loop that reaches its precise fixed point does
/// so *untouched*: within the delay the solve is the exact join fixpoint, and
/// only a bound still loosening afterwards is forced to ⊤. The delay is
/// therefore a precision/latency dial — too small and a converging loop gets
/// widened early (facts lost, checks kept); too large and a non-converging one
/// burns rounds before the widening rescues it. Scaled per function as
/// `node_count + REL_WIDEN_DELAY_BASE`.
pub const REL_WIDEN_DELAY_BASE: u32 = 8;

/// Hard cap on rounds of a relational per-function solve, over and above its
/// widening delay. Past the delay every widening node's bound climbs a chain of
/// height at most 2 per key (`finite → ⊤`), so this is reached only by a
/// pathological CFG — and a solve that reaches it is **discarded** (a
/// must-analysis trusts nothing from a capped-out fixpoint), so the cap costs
/// optimisation and never soundness.
pub const REL_MAX_SOLVE_ROUNDS: u32 = 2 * REL_MAX_KEYS as u32 + 8;

/// Hard cap on how many candidates the whole-program relational fixpoint carries
/// (`hir_analyses::relational::interproc::whole_program`).
///
/// A round of that fixpoint re-solves the program, so the cost scales with the
/// candidate count. The facts it exists to prove are *specific* — a loop
/// invariant and the callee precondition it rests on — so a handful is the shape
/// of a real instance; dozens means the proposal filters matched broadly and the
/// fixpoint is about to spend a large multiple of the whole analysis budget,
/// almost always to prove nothing. Past this cap the tier runs with no candidates
/// at all, which keeps every check — the conservative direction, traced so the
/// drop is never silent.
pub const REL_MAX_WP_CANDIDATES: usize = 96;

/// Hard cap on rounds of an interprocedural / co-inductive relational fixpoint
/// (a summary solve, a loop-invariant refinement). Both descend a finite
/// lattice and settle in at most `candidates + 1` rounds, so this bounds the
/// *cost* rather than the termination; exceeding it discards the result, which
/// keeps every check.
pub const REL_MAX_INTERPROC_ROUNDS: u32 = 16;

/// Rounds an HIR **rewrite** fixpoint runs before it stops
/// (`hir_passes::dce`, `hir_passes::inline_trivial`). Both re-run their own
/// rewrite until a round changes nothing: DCE because dropping one binding can
/// kill the next, trivial inlining because a substituted body is re-scanned.
/// Neither can need many rounds — a trivial body is call-free by construction,
/// and a DCE round that removes nothing is the last one — so three is the shape
/// of a real program with a margin.
///
/// **Which way exhausting it runs.** Every rewrite already performed is
/// individually sound, and the cap only leaves work *undone*: dead code
/// survives, a trivial call is not open-coded. It protects against a
/// pathological input spinning the rewrite loop, and it opens nothing but a
/// missed optimisation. A capped run is therefore **consumed** — the opposite
/// of a proof fixpoint ([`REL_MAX_SOLVE_ROUNDS`]), whose truncated state
/// over-approximates nothing and must be discarded.
pub const HIR_REWRITE_FIXPOINT_ROUNDS: u32 = 3;

/// Hard cap on recursive-descent parser nesting (expressions and types).
/// Deeply-nested input (`((((…))))`, `----…`, `Vec<Vec<Vec<…>>>`) would
/// otherwise recurse to the OS stack limit and abort the process — a DoS,
/// since the parser is the public entry for both `axle build` and the LSP on
/// untrusted editor buffers. Past this depth the parser returns a `ParseError`
/// instead of overflowing. Set below the point where the recursive descent
/// overflows the smallest shipped stack (the Windows main thread's ~1 MB — each
/// nesting level costs several frames), with margin, and far past any
/// hand-written or generated source (real code peaks in the low tens).
pub const MAX_PARSE_DEPTH: usize = 32;

/// Hard cap on nested **statements**: a block inside a block, a body inside a
/// body, one more `else if` on a ladder, a `defer` of a `defer`.
///
/// [`MAX_PARSE_DEPTH`] bounds the recursion the *parser* performs for
/// expressions and types, and a statement nest never passes through those
/// entries. Yet the parser is not the only recursive reader of the tree it
/// builds: sema's lowering, the formatter and the language server each recurse
/// once per level of it, and a statement level costs them far more stack than an
/// expression level. The parser is the one place that can refuse the tree before
/// they see it, so the bound lives here. It sits below the depth at which the
/// heaviest of those readers overflows the smallest shipped stack (a Windows main
/// thread), with margin, and far above what hand-written or generated code
/// nests. A ladder that long is a `match`, and the diagnostic says so.
pub const MAX_STATEMENT_DEPTH: usize = 32;

/// Hard cap on the **links of one chain**: the operators of `a + b + c + …`, the
/// calls and selectors of `a.b().c[0]`, the suffixes of `i32[][]`.
///
/// A chain is built by a loop, so the parser's own recursion stays flat however
/// long it is, and [`MAX_PARSE_DEPTH`] never sees it. The tree it leaves is as
/// deep as the chain is long, though, and every reader of the tree recurses along
/// it. The bound is the longest chain the parser will fold: below where the
/// heaviest reader overflows the smallest shipped stack once it also carries the
/// deepest nest the other caps admit, and above any expression written by hand
/// (a generated one is split over `let` bindings).
pub const MAX_EXPRESSION_CHAIN: usize = 128;

/// Size in bytes above which an array literal initializer is routed
/// to a heap allocation rather than an entry-block alloca. Below the
/// threshold sema picks `HirAllocStrategy::StackAlloca` ; above, it
/// falls back to `LibcMalloc` / `LibcCalloc`.
pub const STACK_ALLOC_BYTES_MAX: u64 = 32 * 1024;

/// Size in bytes at or above which sema routes a constant-size
/// allocation through the huge-page runtime helpers
/// (`__axle_runtime_huge_alloc` / `_huge_calloc`). Aligned on the
/// Linux 2 MiB transparent huge-page boundary so the mmap-backed
/// allocator can actually use MADV_HUGEPAGE without splintering.
pub const HUGE_PAGE_MIN_BYTES: u64 = 2 * 1024 * 1024;

/// Maximum constant byte length below which a memcpy / memset is
/// emitted inline via `@llvm.memcpy.inline` / `@llvm.memset.inline`.
/// Above the threshold codegen falls back to the non-inline intrinsic
/// (which lets LLVM choose between an inline expansion and a libc
/// call based on its own cost model).
pub const MEMCPY_INLINE_MAX_BYTES: u64 = 64;

/// Maximum recursive statement count in a function body for sema to stamp
/// `InlineHint::Hint` (soft inline suggestion). Above it the decision falls
/// back to `InlineHint::None` and LLVM's cost model takes over.
///
/// Measured on the **expanded** count, because that is the body LLVM's cost
/// model sees — its `alwaysinline` callees have already landed in it. Wider than
/// [`INLINE_ALWAYS_STMT_THRESHOLD`], since "worth suggesting" contains "small
/// enough to force".
///
/// Sized so that two hot helpers of similar shape, such as a heap's push and
/// pop, both stay inside it: a budget that separates a matched pair leaves the
/// larger with no hint at all.
pub const INLINE_HINT_STMT_THRESHOLD: usize = 32;

/// Maximum recursive statement count (statements at every nesting depth, not
/// just top-level) for sema to stamp `InlineHint::Always`. From `-O1` LLVM's
/// cost-model inliner runs, so codegen emits the stamp as an `inlinehint` and
/// the model decides; the tier is the offer, not the verdict. At `-O0` no pass
/// runs, so the stamp is only a record the unoptimised module carries.
///
/// A *moderate* budget: large enough to fold a hot leaf helper with a loop,
/// small enough to bound code growth and compile time. Both directions cost:
/// raising it folds a large body into a hot loop, which pays more in I-cache
/// than the call it replaces, and the **expanded** count cannot drive this
/// tier at all: a body whose expansion is pathological is still one the tier
/// must offer, and the `Always` budget reads the callee's own size. Demoting
/// a small hot helper such as `StringBuilder.append` regresses an append-heavy
/// program.
pub const INLINE_ALWAYS_STMT_THRESHOLD: usize = 16;

/// Largest body that takes `InlineHint::Always` whatever it costs its callers:
/// a getter, a wrapper, a small append. Cheaper folded than called at every
/// site, and the shapes this covers are what
/// [`INLINE_ALWAYS_STMT_THRESHOLD`] exists for.
pub const INLINE_ALWAYS_UNCONDITIONAL_STMT_THRESHOLD: usize = 8;

/// The statements a body between [`INLINE_ALWAYS_UNCONDITIONAL_STMT_THRESHOLD`]
/// and [`INLINE_ALWAYS_STMT_THRESHOLD`] may add to the program by being folded
/// into every call site: its expanded size times the sites past the first.
/// Past it the body takes `InlineHint::Hint`, and LLVM's cost model weighs the
/// sites one by one. The count is global where the body threshold is local — a
/// sixteen-statement helper folded at forty sites, and a chain of such helpers
/// folded into each other, is what grows a function without bound.
pub const INLINE_GROWTH_BUDGET: usize = 512;

/// Maximum count `N` for sema to stack-promote a `T[N]` literal in
/// `expr::mem::collections`. Pairs with
/// [`STACK_ARRAY_BYTES_THRESHOLD`] : both gates must hold. Bounds the
/// at-sema-time clone overhead under a synthesised stack initialiser.
pub const STACK_ARRAY_MAX_COUNT: u64 = 64;

/// Byte budget for a stack-promoted `T[N]` literal. Pairs with
/// [`STACK_ARRAY_MAX_COUNT`]. Keeps the synthesised stack frame
/// growth predictable across nested calls.
pub const STACK_ARRAY_BYTES_THRESHOLD: u64 = 512;

/// Minimum number of parts in a flat `StringConcat` at which codegen emits a
/// single variadic `axle_string_concat_n(parts, count)` call instead of the
/// left-folded chain of N-1 binary `__string_concat` calls. At 2 parts the
/// binary call is strictly cheaper (no parts array to materialise); at 3+ the
/// variadic path replaces the O(N²) prefix recopy with one O(N) pass and one
/// allocation. Sema flattens a `+` chain and an interpolation into the same flat
/// `StringConcat`, so one threshold decides both.
pub const STRING_CONCAT_VARIADIC_MIN_PARTS: usize = 3;

/// Size in bytes of the metadata header prepended to a dynamic-array
/// (`T[]` / `new T[n]`) heap buffer. The buffer layout is
/// `[ i64 capacity | i64 length ] [ T x capacity ]`; the value handed
/// to user code points **past** the header, so every scalar / SIMD GEP
/// addresses element 0 directly and the header is invisible to indexing.
///
/// 16 bytes (not 8) so the returned user pointer keeps the 16-byte
/// alignment `i8x16` SIMD loads rely on — mirrors the `Shared<T>`
/// refcount header (`axle_runtime::refcount`). Honoured by codegen at
/// allocation (`aggregates::array`), at free (`alloc::array_free`,
/// which subtracts it to recover the libc base), and by the dynamic
/// bounds guard (`mem::index`).
pub const ARRAY_HEADER_SIZE: u64 = 16;

/// Byte size of the refcount header (`[ strong | weak | size | pad ]`)
/// that precedes every `Shared<T>` allocation. The user pointer points
/// past it, so `user_ptr - SHARED_HEADER_SIZE` recovers the header (and
/// the libc allocation base). The single source for both the runtime
/// (`axle_runtime::refcount`, which lays out and frees the block) and any
/// compiler-side reasoning about the shared layout — keeping the two from
/// drifting silently (a mismatch corrupts the 16-byte alignment the user
/// payload's SIMD loads rely on, with no diagnostic).
pub const SHARED_HEADER_SIZE: usize = 16;

/// Alignment of a `Shared<T>` allocation — covers the refcount header and
/// any user struct, and matches the 16-byte SIMD-load alignment the array
/// header guarantees. Paired with [`SHARED_HEADER_SIZE`].
pub const SHARED_ALLOC_ALIGN: usize = 16;

/// The alignment the `malloc`-family tiers guarantee: `malloc`, the huge tier,
/// and the payload after a `Shared` or dynamic-array header.
///
/// The arena bump is not among them: it rounds its cursor to each object's own
/// ABI alignment so small leaves pack at their natural stride, so an
/// arena-allocated address carries no claim beyond that alignment.
///
/// A type may ask for more — a SIMD lane asks for its own width — and no tier
/// honours that, so emitted code never claims more than this about an address
/// it did not allocate on the stack. Raising it is a change to every allocator
/// and every matching free, not to this number.
pub const ALLOCATION_ALIGN: u32 = 16;

/// Alignment of an arena chunk's base and of every standalone block the arena
/// serves: the most an arena bump may round its cursor to. The runtime lays its
/// chunks out at it and codegen emits `!(ARENA_ALIGN - 1)` as the bump mask, so
/// the two read one number.
pub const ARENA_ALIGN: u64 = ALLOCATION_ALIGN as u64;

/// Alignment an array element may claim when its LLVM type cannot be named: the
/// byte alignment every address has, so the claim is true of any buffer.
pub const UNNAMED_ELEMENT_ALIGN: u32 = 1;

// The header slot and the whole header must sit inside what the base claim
// covers, or the elements past the header would carry a claim the layout breaks.
const _: () = assert!(ARRAY_HEADER_KIND.width().bytes() <= ALLOCATION_ALIGN as i64);
const _: () = assert!(ARRAY_HEADER_SIZE.is_multiple_of(ALLOCATION_ALIGN as u64));
// An unnamed element claims less than the allocators guarantee, never more.
const _: () = assert!(UNNAMED_ELEMENT_ALIGN < ALLOCATION_ALIGN);

// The `Shared<T>` refcount header field layout, as **byte offsets from the
// user-visible payload pointer** (all negative — the header sits *before*
// the payload). `[ strong: u32 @0 | weak: u32 @4 | size: u64 @8 ]` inside the
// 16-byte header, so from the user pointer they are at `-16 / -12 / -8`.
// This is the single numeric source both the runtime (`shared_obj::Header`,
// asserted field-by-field with `offset_of!`) and codegen (the kernel's
// `SharedHeader` accessors) read — a divergence would address the wrong
// counter and silently corrupt refcounting, so neither side hand-writes an
// offset.

/// The type of both counts. Named here, beside the offsets, because it is the
/// same fact: the width of the strong field *is* the distance to the weak one,
/// and a reader that took the two from different places could disagree with
/// itself. Codegen reads it through the kernel's header accessors, which build
/// the LLVM type from it rather than spelling one.
pub const SHARED_COUNT_KIND: IntKind = IntKind::U32;
/// The type of the payload-size field. See [`SHARED_COUNT_KIND`].
pub const SHARED_SIZE_KIND: IntKind = IntKind::U64;

/// Byte offset from a `Shared<T>` user pointer to its **strong** count (the
/// first header field, at header offset 0).
pub const SHARED_STRONG_OFFSET: i64 = -(SHARED_HEADER_SIZE as i64);
/// Byte offset from a `Shared<T>` user pointer to its **weak** count — one
/// count past the strong one.
pub const SHARED_WEAK_OFFSET: i64 = SHARED_STRONG_OFFSET + SHARED_COUNT_KIND.width().bytes();
/// Byte offset from a `Shared<T>` user pointer to its payload-**size** field,
/// read on dealloc to rebuild the free `Layout`.
pub const SHARED_SIZE_OFFSET: i64 = SHARED_WEAK_OFFSET + SHARED_COUNT_KIND.width().bytes();

// The three fields tile the header exactly, and the assertion is over the
// widths themselves rather than over literals that happen to match them.
const _: () = assert!(
    2 * SHARED_COUNT_KIND.width().bytes() + SHARED_SIZE_KIND.width().bytes()
        == SHARED_HEADER_SIZE as i64
);
const _: () = assert!(SHARED_SIZE_OFFSET + SHARED_SIZE_KIND.width().bytes() == 0);

/// The **pre-decrement** strong count that means "the caller just dropped the
/// last strong reference and now owns the teardown". The one value in the
/// refcount protocol that is genuinely **shared** across the crate boundary:
/// the runtime `axle_refcount_decrement` returns it (as its `i32` result) on
/// the last drop, and codegen's inlined decrement compares the pre-decrement
/// value against it (`prev == REFCOUNT_LAST_DROP`) to branch to the destructor
/// and free. Centralising it keeps the inlined fast path and the linked
/// staticlib body from drifting on the exact value that decides whether a block
/// is freed: a divergence there is a silent use-after-free / leak, no diagnostic.
///
/// The *initial* strong / weak counts are **not** here: only the runtime writes
/// them (`axle_shared_alloc`), codegen never observes them, so they live as
/// runtime-local consts (`axle_runtime::refcount`) rather than as a
/// cross-crate contract.
pub const REFCOUNT_LAST_DROP: u32 = 1;

/// The type of both dynamic-array header slots. Named beside the offsets for
/// [`SHARED_COUNT_KIND`]'s reason: the width of the capacity field *is* the
/// distance to the length one, so a reader taking the two from different places
/// could disagree with itself. Codegen reads it through the kernel's
/// `array_len_field` / `array_cap_field`, which build the LLVM type from it.
pub const ARRAY_HEADER_KIND: IntKind = IntKind::I64;

/// Byte offset from the user-visible dynamic-array pointer to its
/// length slot — the count of live elements, read by the dynamic
/// bounds guard and the `FreeArray` element-cleanup walk.
pub const ARRAY_LEN_OFFSET: i64 = -ARRAY_HEADER_KIND.width().bytes();

/// Byte offset from the user-visible dynamic-array pointer to its
/// capacity slot — the allocated element count, and the start of the
/// libc allocation that `free` must release.
pub const ARRAY_CAP_OFFSET: i64 = ARRAY_LEN_OFFSET - ARRAY_HEADER_KIND.width().bytes();

/// Size in bytes of the length header that precedes every `string`
/// payload. A `string` value points at byte 0 of the UTF-8 data; the
/// `i64` byte length lives in the 8 bytes immediately before it (at
/// `ptr - STRING_HEADER_SIZE`), which is also the start of the libc
/// allocation `axle_string_free` releases. The payload stays
/// NUL-terminated for C interop. This makes `length` / `byteAt` O(1)
/// without widening the FFI representation (a `string` is still a single
/// pointer, so the Windows x64 by-value aggregate ABI is never triggered;
/// see `axle_runtime::marshal`).
pub const STRING_HEADER_SIZE: u64 = STRING_LEN_KIND.width().bytes() as u64;

/// The type of a `string`'s length slot — the whole of its header, so the
/// width and [`STRING_HEADER_SIZE`] are one fact rather than two that agree.
/// The high bit is the static-literal tag ([`STRING_STATIC_LEN_TAG`]), which is
/// why the slot is read and masked rather than taken as a count.
pub const STRING_LEN_KIND: IntKind = IntKind::I64;

/// Byte offset from a `string` payload pointer to its length slot: the header
/// is the slot, so the offset is its width back.
pub const STRING_LEN_OFFSET: i64 = -STRING_LEN_KIND.width().bytes();

/// Bytes a `string` allocation costs beyond its payload — the length header in
/// front of it plus the trailing NUL behind it. A buffer for a `len`-byte
/// payload therefore spans `len + STRING_ALLOC_OVERHEAD_BYTES`.
///
/// The **total is the size class**: the string-buffer recycler
/// (`axle_runtime::string_cache`) keys a block's free-list on it, and rounds it
/// up, so two sites that disagree by one byte agree on the class for most
/// lengths and disagree on exactly those that straddle a class boundary. A
/// `len` of 7 gives 15 against 16 — one class, no symptom; a `len` of 8 gives
/// 16 against 17 — classes 16 and 24, and a block goes back into a list that
/// promises eight bytes more than it has. A heap overflow on a fraction of the
/// lengths is the failure this constant exists to make impossible.
///
/// So it is written once and read by all four sites that build or unbuild the
/// layout: `alloc_string_uninit` and `MsgBuf::release` in the runtime,
/// `axle_string_free`'s leaf (which restates it as a literal because it
/// compiles standalone, re-anchored here by a `const` assertion in `marshal`),
/// and codegen's inlined `__string_clone` fast path.
pub const STRING_ALLOC_OVERHEAD_BYTES: u64 = STRING_HEADER_SIZE + 1;

/// Largest payload a `string` allocation may carry, in bytes — the ceiling
/// above which `STRING_HEADER_SIZE + len + 1` would pass the allocator's
/// `isize::MAX` limit and wrap to a small request that the payload copy would
/// then overrun. `i64::MAX` because every supported target is 64-bit, so the
/// allocator ceiling is `isize::MAX == i64::MAX`.
///
/// Read by **both** writers of the string layout: the runtime's
/// `alloc_string_uninit` (`axle_runtime::marshal`) and codegen's inlined
/// `__string_clone` fast path, which routes any length above it to the runtime
/// shim — the sole owner of the out-of-memory contract. A local copy on either
/// side would be a heap-overflow channel, which is why the bound lives here and
/// not at either site.
pub const STRING_MAX_PAYLOAD_BYTES: u64 = i64::MAX as u64 - STRING_HEADER_SIZE - 1;

/// High bit of a `string`'s `i64` length header, set on a **static**
/// (string-literal) buffer that lives in the binary's read-only data,
/// not on the libc heap. `axle_string_free` reads it and no-ops instead
/// of `libc::free`-ing a non-heap pointer; the length readers
/// (`AxleString::len`, `axle_string_byte_len`) mask it off. Real byte
/// lengths are `< 2^63`, so the bit is always free to carry the tag.
///
/// This is the single discriminator that lets ownership analysis emit
/// `axle_string_free` on **any** `string` value — owned buffers are
/// reclaimed, literals are skipped — without a static owned-vs-literal
/// proof the type system cannot give (a `string` read back from a field
/// / array / parameter has lost its origin). Set by codegen on every
/// literal global, honoured by the runtime.
pub const STRING_STATIC_LEN_TAG: u64 = 1 << 63;

/// Baseline SIMD vector width in bits when no wider CPU capability is
/// assumed — 128 bits (SSE2 on x86-64, NEON on AArch64), available on
/// every supported target. `hir_passes::auto_vectorize` picks its lane
/// count as `SIMD_BASELINE_LANE_BITS / elem_bits` so a rewritten loop
/// is legal without a runtime feature probe; wider widths (AVX2/512)
/// would need a capability probe.
pub const SIMD_BASELINE_LANE_BITS: u32 = 128;

/// Minimum *constant* trip count for `auto_vectorize` to rewrite a
/// loop whose bounds are both compile-time literals. Below this the
/// vector main loop plus scalar tail is not worth the code growth, so
/// the loop is left scalar (LLVM's own vectoriser may still act on the
/// hint). A runtime trip count is rewritten regardless — the main loop
/// simply runs zero times for a small `n` and only the tail executes.
///
/// The same floor gates `NoVectorize`: `hir_analyses::loop_unroll` compares an
/// exact count strictly below it, and `hir_analyses::short_trip` compares a
/// ceiling at or below it, since a loop that can reach the floor mostly runs
/// fewer iterations than it.
pub const AUTOVEC_MIN_TRIP_COUNT: u64 = 8;

/// Unroll factor stamped on a `for-of` loop whose body holds a
/// non-affine indexed read (the index is not the induction variable):
/// several iterations in flight break the serial dependence between the
/// index computation and the load-modify-store it feeds. Read by
/// `hir_analyses::loop_unroll`. Distinct in meaning from
/// [`AUTOVEC_MIN_TRIP_COUNT`] even though the value coincides — this is
/// a tuning factor for the unroll directive, not a vectorisation gate.
///
/// What it buys is instruction-level parallelism, **not** the cache miss. Its
/// gain against the same loop with no directive *falls* as the table grows,
/// monotonically: a table that fits L1 is where it pays most, because there
/// the load is cheap enough that the serial chain is the whole cost, and a
/// table that misses to DRAM is where it pays least, because the miss
/// dominates whatever the chain does.
///
/// So the factor is **not** gated on the table's size. A floor at the L1 size
/// is what the miss-latency reading would call for, and it is a net loss: small
/// histograms, as in `tests/bench/algorithms/nucleotides`, are exactly the
/// tables such a floor would drop.
pub const RANDOM_ACCESS_UNROLL_FACTOR: u32 = 8;

/// [`RANDOM_ACCESS_UNROLL_FACTOR`] as the `NonZeroU32` an unroll directive
/// carries.
pub const RANDOM_ACCESS_UNROLL_FACTOR_NONZERO: NonZeroU32 = non_zero(RANDOM_ACCESS_UNROLL_FACTOR);

/// Largest loop body, counted in HIR statements plus expressions, that still
/// earns the [`RANDOM_ACCESS_UNROLL_FACTOR`] boost.
///
/// The boost overlaps the index-then-load chain of several iterations, which
/// only matters when that chain is most of the body. In a large body the
/// chain is a small share, so the factor copies the whole body for no extra
/// overlap and the cost lands in code size and instruction-cache pressure —
/// and inlining clones such loops, multiplying it.
///
/// Conservative in the direction of **smaller code**: a loop just over the
/// bound loses the boost and the memory-level parallelism it bought, which is
/// the cheaper error. The bound sits above the widest k-mer histogram loop in
/// `tests/bench/algorithms/nucleotides`, the shape the boost exists for.
pub const RANDOM_ACCESS_BOOST_BODY_COST_MAX: u32 = 160;

/// How many iterations ahead a gather prefetch reaches.
///
/// A count of iterations, not a size: it says how far in front of the load the
/// hint is issued, and what it has to cover is memory latency measured in
/// cycles — which does not vary between machines the way a cache size does.
///
/// The gain has an interior optimum with a broad flat middle, and this sits in
/// it: too short and the line has not arrived when the load wants it, too long
/// and it is evicted before the load reaches it.
///
/// **The threshold that decides *whether* to hint is deliberately not here.**
/// It is the last-level cache size, a property of the machine the program runs
/// on rather than of the one that compiled it, so it is asked of the runtime.
pub const PREFETCH_DISTANCE: u32 = 128;

/// Lane width, in bits, an AVX2 host executes natively (`f32x8`,
/// `i32x8`, …). Selected by `SimdCapabilities::max_lane_bits`.
pub const SIMD_AVX2_LANE_BITS: u32 = 256;

/// Lane width, in bits, an AVX-512F host executes natively (`f32x16`,
/// `i32x16`, …). Selected by `SimdCapabilities::max_lane_bits`.
pub const SIMD_AVX512_LANE_BITS: u32 = 512;

/// Lane counts the `<scalar>x<lanes>` surface spelling (`i32x4`, `f64x2`)
/// accepts: the widths LLVM takes at the IR level that map to a real register
/// on the supported targets, from SSE to AVX-512. A 5-lane or 100-lane spelling
/// is a typo, not a SIMD intent, so the parser leaves it a plain name. Read by
/// the parser's SIMD sugar and by the language server's lexical colouring.
pub const SIMD_SURFACE_LANE_COUNTS: &[u32] = &[2, 4, 8, 16, 32, 64];

/// Unroll factor stamped on the vector main loop `auto_vectorize` emits.
/// One vector op per iteration leaves the loop latency-bound: the store
/// depends on the load and the arithmetic, and LLVM does not interleave a
/// loop that is already vectorised by hand. Running several independent
/// vector iterations in flight hides that latency. Read by
/// `hir_analyses::loop_unroll`.
pub const AUTOVEC_INTERLEAVE_FACTOR: u32 = 4;

/// [`AUTOVEC_INTERLEAVE_FACTOR`] as the `NonZeroU32` an unroll directive
/// carries.
pub const AUTOVEC_INTERLEAVE_FACTOR_NONZERO: NonZeroU32 = non_zero(AUTOVEC_INTERLEAVE_FACTOR);

/// The most independent vector accumulators the auto-vectoriser splits one
/// reduction across. A reduction's loop-carried chain is one dependent vector
/// operation per iteration, so the loop runs at that operation's latency rather
/// than its throughput; several chains, each folding every Nth vector, hide the
/// latency, and are combined once after the loop. Read by
/// `hir_passes::auto_vectorize`.
pub const AUTOVEC_REDUCTION_ACCUMULATORS: u32 = 4;

/// Inclusive upper bound of the `0..K` window the loop-unroll
/// suppression detector treats as "small-trip" (its unroll is capped
/// when the body also holds a heavy inner loop). Read by
/// `hir_analyses::loop_unroll`.
pub const SMALL_TRIP_MAX: i64 = 8;

/// `(elem_tag, lanes)` pairs whose fused multiply-add has a CPU-dispatched
/// kernel in `axle_runtime::simd_dispatch`.
///
/// `elem_tag` is the string suffix in the ABI symbol
/// (`__axle_simd_fma_f32x4` → `"f32"`, lanes = 4). This is the single
/// source of truth consumed by both:
/// - `axle_codegen` — `RuntimeKernel::for_fma` routes these shapes to the
///   runtime trampoline on a target without FMA, instead of the inline LLVM
///   intrinsic.
/// - `axle_runtime` — the `define_fma_shape!` macro registers exactly these
///   shapes in the dispatch table.
///
/// Divergence between the two consumers causes either a link error
/// (shape in codegen but not in runtime) or a silent perf loss (shape
/// in runtime but not in codegen, so the kernel is never called).
pub const SIMD_DISPATCH_SHAPES: &[(&str, u32)] = &[("f32", 4), ("f32", 8), ("f64", 2), ("f64", 4)];

/// The value `__axle_simd_init` stores in the host's CPU-level byte
/// (`abi::symbol::SIMD_CPU_LEVEL`) for an `x86-64-v3` host or better: the
/// runtime's `CpuLevel` ordinal, `Baseline = 0`, `V2 = 1`, `V3 = 2`, `V4 = 3`.
/// The switch into a function's v3 copy tests the byte against it; the byte
/// starts at `0`, so a read before the probe takes the compiled-level copy.
pub const SIMD_CPU_LEVEL_V3: u8 = 2;

/// The same byte's value for an `x86-64-v4` (AVX-512) host: the switch into a
/// function's v4 copy tests the byte against it, before the v3 test, so a host
/// below it falls through to the v3 copy.
pub const SIMD_CPU_LEVEL_V4: u8 = 3;

/// The most statements a function body may hold and still be given an
/// `x86-64-v3` copy: the copy doubles the function's code, so a body past it
/// keeps its one compiled-level version.
pub const SIMD_MULTIVERSION_MAX_STMTS: usize = 400;

/// The fewest statements a loop-free body holding only wide vector work must
/// have to be given a copy. A copy is entered through a call no caller of the
/// build's level can inline, plus the switch: a body that runs its few wide
/// operations once per call pays that fixed cost without a loop to spread it
/// over, and costs more than the narrower registers of the build's level.
/// Exact `fma` is exempt: at the build's level it is a call into a
/// CPU-selected kernel, not instructions.
pub const SIMD_MULTIVERSION_MIN_LOOP_FREE_STMTS: usize = 16;

/// The fewest statements a function must hold outside a hot loop for that
/// loop to move into a function of its own and take the `x86-64-v3` copy
/// alone. Below it the function is little more than the loop, and copying
/// it whole costs about as much code and spares the call.
pub const SIMD_LOOP_OUTLINE_MIN_SURROUNDING_STMTS: usize = 6;

// ── Arena mark bit-packing ────────────────────────────────────────────────
//
// A `mark` snapshots the allocator state into one `u64` that `reset_to_mark`
// rewinds to, packed and unpacked in two places that must agree bit-for-bit —
// the runtime (`axle_arena_mark` / `axle_arena_reset_to_mark`) and the
// codegen-inlined fast path (`axle_codegen_lowering::alloc::arena_inline`) — or a rewind restores a
// fabricated state, freeing a live object or leaking.
//
//   bits 48..64 — `chunks.len()`     (saturating 16-bit)
//   bits 32..48 — `big_allocs.len()` (saturating 16-bit)
//   bits  0..32 — bump cursor within the active chunk (32-bit)

/// Left-shift of the `chunks.len()` field in a packed arena mark (its low bit
/// sits at bit 48). Read by both the runtime pack/unpack and the codegen
/// inline pack/unpack.
pub const ARENA_MARK_CHUNKS_SHIFT: u32 = 48;
/// Left-shift of the `big_allocs.len()` field in a packed arena mark (low bit
/// at bit 32) — i.e. the width of the cursor field below it.
pub const ARENA_MARK_BIGS_SHIFT: u32 = 32;
/// Mask of one packed count field once shifted down to bit 0 (16 bits). Both
/// the `chunks` and `bigs` counts occupy a 16-bit field; the runtime's
/// allocation paths refuse to grow either table past it, so a count never shifts
/// bits past its field into a neighbour.
pub const ARENA_MARK_COUNT_MASK: u64 = 0xFFFF;
/// Mask of the packed cursor field (the low 32 bits of the mark).
pub const ARENA_MARK_CURSOR_MASK: u64 = 0xFFFF_FFFF;

// The cursor field is [0, 32), the bigs field [32, 48), the chunks field
// [48, 64): they tile the u64 with no gap and no overlap. Anchoring each shift
// / mask to the others fails the build if one is edited in isolation.
const _: () = assert!(ARENA_MARK_CURSOR_MASK == (1u64 << 32) - 1);
const _: () = assert!(ARENA_MARK_COUNT_MASK == (1u64 << 16) - 1);
// The bigs field starts exactly where the cursor field ends (32 bits wide).
const _: () = assert!(ARENA_MARK_BIGS_SHIFT == 32);
// The chunks field starts exactly where the 16-bit bigs field ends.
const _: () = assert!(ARENA_MARK_CHUNKS_SHIFT == ARENA_MARK_BIGS_SHIFT + 16);
// The chunks field is the top 16 bits: its shift plus its width fills the u64.
const _: () = assert!(ARENA_MARK_CHUNKS_SHIFT + 16 == 64);

// Cross-module contracts, enforced at compile time. The
// values themselves are arbitrary, but the *relationships* between them
// encode layout / routing invariants codegen and sema both rely on; a
// change to one constant without the others would silently corrupt the
// dynamic-array layout or misroute an allocation tier. A `const` assert
// breaks the build at the edit site rather than waiting for a test run.

// Dynamic-array header layout: [ cap @ -16 | len @ -8 ][ data @ 0 ]. The
// header runs from the capacity slot up to the user pointer; the two i64
// slots are 8 bytes apart; the user pointer stays 16-byte aligned for
// `i8x16` loads.
const _: () = assert!(ARRAY_CAP_OFFSET < ARRAY_LEN_OFFSET);
const _: () = assert!(ARRAY_LEN_OFFSET < 0);
// The length slot ends exactly at the user pointer, and the two slots tile the
// header — so a slot reached at one width and sized at another fails here
// rather than reading across a field boundary at run time.
const _: () = assert!(ARRAY_LEN_OFFSET + ARRAY_HEADER_KIND.width().bytes() == 0);
const _: () = assert!(2 * ARRAY_HEADER_KIND.width().bytes() == ARRAY_HEADER_SIZE as i64);
const _: () = assert!(ARRAY_HEADER_SIZE == (-ARRAY_CAP_OFFSET) as u64);
// 16-byte aligned so the returned user pointer keeps `i8x16` alignment.
#[allow(clippy::manual_is_multiple_of)]
const _: () = assert!(ARRAY_HEADER_SIZE % 16 == 0);
// The shared and array headers share one 16-byte, 16-aligned shape so a
// user payload keeps SIMD-load alignment under either allocator. Tie them
// here so a change to one without the other fails the build.
const _: () = assert!(SHARED_HEADER_SIZE as u64 == ARRAY_HEADER_SIZE);
const _: () = assert!(SHARED_ALLOC_ALIGN == SHARED_HEADER_SIZE);
// What code may claim about an address is what the headers and the shared
// allocator hand back; a tier aligned less would make every such claim a fault.
const _: () = assert!(SHARED_ALLOC_ALIGN == ALLOCATION_ALIGN as usize);
const _: () = assert!(ARRAY_HEADER_SIZE.is_multiple_of(ALLOCATION_ALIGN as u64));

// A `string`'s header is its length slot and nothing else, so the offset, the
// width and the header size are one number written three ways.
const _: () = assert!(STRING_LEN_OFFSET + STRING_LEN_KIND.width().bytes() == 0);
const _: () = assert!(STRING_HEADER_SIZE == (-STRING_LEN_OFFSET) as u64);

// The baseline vector width must be a power of two and at least 64 bits:
// a power-of-two width ≥ 64 divides evenly into a lane count for every
// supported element width (8/16/32/64), so `auto_vectorize` never
// computes a fractional lane count.
const _: () = assert!(SIMD_BASELINE_LANE_BITS.count_ones() == 1);
const _: () = assert!(SIMD_BASELINE_LANE_BITS >= 64);
// The wider lane widths are powers of two and strictly ordered above the
// baseline, so `max_lane_bits` never narrows a host's vectors.
/// Expanded-statement weight one codegen unit is worth splitting for.
///
/// A program lighter than this compiles in one module: every extra unit merges
/// the stdlib bitcode into its own module, prunes it and runs its own pass
/// pipeline, and that fixed cost is only repaid when LLVM's backend — the stage
/// that grows with the module handed to it — is what the build is waiting on.
/// Below the floor it is not.
///
/// Shared because sema stamps the weight (`HirFunction::expanded_size`) and
/// codegen decides the count from it, and a build that split on one threshold
/// and sized on another would answer neither question.
pub const CODEGEN_UNIT_MIN_WEIGHT: u64 = 10_000;

/// Hard ceiling on codegen units, whatever the machine reports and whatever
/// `--codegen-units` asks for.
///
/// The wall clock of a split build is bounded below by its single largest
/// function, so past a handful of units the extra ones buy nothing and each
/// still pays the per-unit stdlib merge, its own LLVM context on its own
/// thread, its own object file, and a longer linker command line. Applied in
/// `axle_codegen_lowering::units::plan`, the one door both the derived count and an
/// explicit request go through, so an explicit request cannot open an
/// unbounded number of threads.
pub const CODEGEN_UNITS_MAX: usize = 8;

/// Largest expanded size, in statements, of a body that carries no inline stamp
/// and that a split build still defines in every unit.
///
/// A body owned by one unit is a `declare` in the others, so the inliner there
/// can never fold it and every call into it stays a call. Sema stamps `Hint`
/// only up to [`INLINE_HINT_STMT_THRESHOLD`], yet a body well past that is
/// still small enough for LLVM's cost model to fold at a hot call site. This
/// ceiling is the point where the fixed cost of lowering the body once per unit
/// stops being repaid by letting every unit's model see it: past it a body is
/// owned by one unit, as a large function always was.
pub const CODEGEN_UNIT_REPLICATE_MAX_STMTS: u32 = 64;

const _: () = assert!(SIMD_AVX2_LANE_BITS.count_ones() == 1);
const _: () = assert!(SIMD_AVX512_LANE_BITS.count_ones() == 1);
const _: () = assert!(SIMD_BASELINE_LANE_BITS < SIMD_AVX2_LANE_BITS);
const _: () = assert!(SIMD_AVX2_LANE_BITS < SIMD_AVX512_LANE_BITS);

// Allocation tiers are ordered: stack-array budget ⊆ stack-alloc max ⊆
// huge-page floor, and the huge-page floor sits on the 2 MiB boundary.
const _: () = assert!(STACK_ARRAY_BYTES_THRESHOLD <= STACK_ALLOC_BYTES_MAX);
const _: () = assert!(STACK_ALLOC_BYTES_MAX < HUGE_PAGE_MIN_BYTES);
const _: () = assert!(HUGE_PAGE_MIN_BYTES == 2 * 1024 * 1024);

// The unroll factors are non-zero: `non_zero` fails the build for the
// `*_NONZERO` twins, and these keep the plain constants honest on their own.
const _: () = assert!(RANDOM_ACCESS_UNROLL_FACTOR > 0);
// A zero bound would refuse the boost to every loop.
const _: () = assert!(RANDOM_ACCESS_BOOST_BODY_COST_MAX > 0);
// A zero distance would prefetch the line the loop is already reading.
const _: () = assert!(PREFETCH_DISTANCE > 0);
const _: () = assert!(AUTOVEC_INTERLEAVE_FACTOR > 0);
// Zero accumulators would leave a reduction with no chain to fold into.
const _: () = assert!(AUTOVEC_REDUCTION_ACCUMULATORS > 0);
// The small-trip window is a positive count.
const _: () = assert!(SMALL_TRIP_MAX > 0);
// A codegen-unit ceiling of zero would ask for a build that emits nothing, and
// a zero floor would split every hello-world.
const _: () = assert!(CODEGEN_UNITS_MAX > 0);
const _: () = assert!(CODEGEN_UNIT_MIN_WEIGHT > 0);
// A ceiling under the hint tier would replicate fewer bodies than the tier
// already does and leave the rule it extends with nothing to add.
const _: () = assert!(CODEGEN_UNIT_REPLICATE_MAX_STMTS as usize >= INLINE_HINT_STMT_THRESHOLD);

/// Largest byte count a single `readAsync` may ask the reactor for, whatever
/// the caller passed.
///
/// A ceiling and not a measurement: it bounds one allocation made on behalf of
/// a caller who may have computed the size from a network peer's number, so a
/// hostile length becomes a short read instead of a megabyte-scale allocation
/// per pending read. A caller wanting more issues a second read.
pub const ASYNC_READ_MAX_BYTES: i32 = 1 << 20;
