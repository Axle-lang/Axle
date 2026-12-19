//! Allocation strategy stamped by sema, read by codegen.
//!
//! Sema decides *where* an object is allocated (stack / arena / heap /
//! huge-page / refcount / stdlib-FFI) by combining escape analysis,
//! static size, and the required tier. Codegen reads the variant and
//! emits the matching call/intrinsic; it does not inspect the
//! count/size to choose a tier.
//!
//! See `axle_sema_passes::hir_analyses::alloc_routing` for the
//! classifier that fills these fields.

/// Finalised allocation mode. The heap tiers come in a `Zeroed` and an
/// `Unzeroed` flavour: the tier and what the buffer holds on return are one
/// verdict, decided together by `alloc_routing` from the `DataInit` /
/// `FillElision` stamps and the fill value, so codegen picks the call from the
/// variant alone and the two cannot diverge. Each variant maps 1:1 onto a precise
/// LLVM emission path — no codegen-side fallback, no post-hoc
/// inference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum HirAllocStrategy {
    /// Entry-block `alloca [N x T]` (+ optional memset). Reserved
    /// for `T[N](v)` arrays where N is constant and
    /// `N * sizeof(T) <= axle_common::limits::STACK_ALLOC_BYTES_MAX`,
    /// and for a `new T[N]` buffer of plain scalars that
    /// [`crate::FrameConfinement`] proved reachable only from its
    /// frame — there the slot also holds the `[capacity|length]`
    /// header, within the same bound. Escape analysis must have
    /// proved the buffer does not outlive its frame before this
    /// strategy becomes eligible.
    StackAlloca,

    /// libc `calloc(count, size)` — zero-initialised in one call. Selected
    /// for a `T[N](0)` whose `count` and `size` are constants with a product
    /// below the huge-page threshold, and for a zeroed `new T[n]` of any
    /// count on the libc tier (`calloc(1, total)`, header included). If
    /// `unzeroed_alloc` has proved that the immediately-following
    /// initialisation overwrites every element, sema downgrades to
    /// [`Self::LibcUnzeroed`].
    LibcZeroed,

    /// `__axle_runtime_huge_calloc(count, size)` — mmap +
    /// MADV_HUGEPAGE + zero-fill. Selected when
    /// `count * size >= axle_common::limits::HUGE_PAGE_MIN_BYTES`
    /// and both operands are constants.
    HugeZeroed,

    /// libc `malloc(N)`. Used for dynamic-count arrays, and for
    /// constant-count arrays above the stack threshold and below
    /// the huge-page threshold (when the zero-init can be skipped).
    LibcUnzeroed,

    /// `__axle_runtime_huge_alloc(size)` — allocation only, no
    /// zero-fill. Used when the allocation is above the huge-page
    /// threshold but `unzeroed_alloc` proved zero-init is unnecessary.
    HugeUnzeroed,

    /// Bump-allocation in the function's arena. Selected by
    /// `transforms::escape::arena` when the value never escapes the
    /// arena-anchored scope.
    ArenaBump,

    /// `axle_shared_alloc(size)` — 16-byte refcount header + payload.
    /// Used for `Shared<T>`.
    SharedAlloc,

    /// Stdlib FFI construction: `__axle_stdlib_<Class>_new(args)`
    /// returns an integer handle. No alloca/malloc emitted on the
    /// Axle side.
    StdlibFfiHandle,
}

impl Default for HirAllocStrategy {
    /// `LibcUnzeroed` — the most conservative strategy (always correct,
    /// not always fastest). `alloc_routing::run` overrides the
    /// default for every reachable allocation site.
    fn default() -> Self {
        Self::LibcUnzeroed
    }
}

impl HirAllocStrategy {
    /// Whether the allocator itself returns zeroed bytes, so a buffer that must
    /// start zeroed needs no clearing pass after it. The calloc tiers do; the
    /// huge one gets its zeros from fresh kernel pages, which a `memset` would
    /// only fault in.
    pub fn zeroes_on_allocation(self) -> bool {
        match self {
            Self::LibcZeroed | Self::HugeZeroed => true,
            Self::StackAlloca
            | Self::LibcUnzeroed
            | Self::HugeUnzeroed
            | Self::ArenaBump
            | Self::SharedAlloc
            | Self::StdlibFfiHandle => false,
        }
    }
}

/// Runtime guard for `new T[count]`. Sema decides whether a
/// dynamic `count >= 0` check must be emitted; codegen reads the
/// field and elides the guard when sema marked it [`Self::None`].
///
/// A `count` of zero is a valid, empty (header-only) allocation: the
/// buffer always carries the `[capacity|length]` header, so the real
/// request is `header + 0` bytes, never a platform-dependent
/// `malloc(0)`. Only a **negative** count is rejected — it underflows
/// the unsigned byte-size product to a huge value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ArrayCountCheck {
    /// No runtime guard — sema proved `count` is non-negative
    /// (typically a non-negative literal).
    None,
    /// Guard required — codegen emits `if count < 0 { panic }`.
    RequireNonNegative,
}

impl ArrayCountCheck {
    /// The guard left once `proof` is known: a guard is only ever discharged,
    /// never put back.
    pub fn discharged_by(self, proof: Self) -> Self {
        match (self, proof) {
            (Self::None, _) | (_, Self::None) => Self::None,
            (Self::RequireNonNegative, Self::RequireNonNegative) => Self::RequireNonNegative,
        }
    }
}

impl Default for ArrayCountCheck {
    /// Conservative default: emit the guard. `alloc_routing::run`
    /// downgrades to [`Self::None`] when the count is provably
    /// non-negative.
    fn default() -> Self {
        Self::RequireNonNegative
    }
}

/// The largest element count sema proved an array allocation can be asked for.
///
/// Discharges the `count × sizeof(elem)` overflow trap: the product cannot wrap
/// when the ceiling times the element size fits, so the checked arithmetic is
/// dead weight. A separate fact from [`ArrayCountCheck`], which discharges the
/// sign test; the two guards cover each other, so neither is dropped on the
/// strength of the other's proof.
///
/// Per-compilation: stamped by `hir_analyses::array_count_check_downgrade`
/// from `range`'s intervals and never serialised, so a body carried in the
/// stdlib metadata arrives `Unproven` and is re-stamped by the compile that
/// consumes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum CountCeiling {
    /// No finite, non-negative upper bound is known: the checked arithmetic stays.
    #[default]
    Unproven,
    /// The count is at most this many elements, and never negative.
    AtMost(u64),
}

impl CountCeiling {
    /// The ceiling once `other` is known too. Both bound the same count, so the
    /// smaller holds, and an unproven side adds nothing.
    pub fn tightened_by(self, other: Self) -> Self {
        match (self, other) {
            (Self::AtMost(mine), Self::AtMost(theirs)) => Self::AtMost(mine.min(theirs)),
            (Self::AtMost(bound), Self::Unproven) | (Self::Unproven, Self::AtMost(bound)) => {
                Self::AtMost(bound)
            }
            (Self::Unproven, Self::Unproven) => Self::Unproven,
        }
    }
}

/// What sema proved about the element count of one array allocation, read by
/// codegen to decide which of its two guards to emit.
///
/// Defaults to the conservative answer on both axes: a sign test and checked
/// size arithmetic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct ArrayCountProof {
    /// Whether the `count >= 0` guard is emitted.
    pub check: ArrayCountCheck,
    /// The ceiling that discharges the size-overflow trap.
    pub ceiling: CountCeiling,
}

impl ArrayCountProof {
    /// What the allocation records once `proof` is known. One rule for both
    /// halves: the sign guard is only ever discharged, never put back, and the
    /// ceiling only ever tightens.
    pub fn concluded_by(self, proof: Self) -> Self {
        ArrayCountProof {
            check: self.check.discharged_by(proof.check),
            ceiling: self.ceiling.tightened_by(proof.ceiling),
        }
    }
}
