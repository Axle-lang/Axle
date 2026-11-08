//! Allocation strategy stamped by sema, read by codegen.
//!
//! Sema decides *where* an object is allocated (stack / arena / heap /
//! huge-page / refcount / stdlib-FFI) by combining escape analysis,
//! static size, and the required tier. Codegen reads the variant and
//! emits the matching call/intrinsic; it does not inspect the
//! count/size to choose a tier.
//!
//! See `axle_sema::hir_analyses::alloc_routing` for the
//! classifier that fills these fields.

/// Finalised allocation mode. Each variant maps 1:1 onto a precise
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

    /// libc `calloc(count, size)` — zero-initialised in one call.
    /// Selected when both `count` and `size` are constants and the
    /// product is below the huge-page threshold. If
    /// `uninit_alloc` has proved that the immediately-following
    /// initialisation overwrites every element, sema downgrades to
    /// [`Self::LibcMalloc`].
    LibcCalloc,

    /// `__axle_runtime_huge_calloc(count, size)` — mmap +
    /// MADV_HUGEPAGE + zero-fill. Selected when
    /// `count * size >= axle_common::limits::HUGE_PAGE_MIN_BYTES`
    /// and both operands are constants.
    HugeCalloc,

    /// libc `malloc(N)`. Used for dynamic-count arrays, and for
    /// constant-count arrays above the stack threshold and below
    /// the huge-page threshold (when the zero-init can be skipped).
    LibcMalloc,

    /// `__axle_runtime_huge_alloc(size)` — allocation only, no
    /// zero-fill. Used when the allocation is above the huge-page
    /// threshold but `uninit_alloc` proved zero-init is unnecessary.
    HugeAlloc,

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
    /// `LibcMalloc` — the most conservative strategy (always correct,
    /// not always fastest). `alloc_routing::run` overrides the
    /// default for every reachable allocation site.
    fn default() -> Self {
        Self::LibcMalloc
    }
}

impl HirAllocStrategy {
    /// Whether the allocator itself returns zeroed bytes, so a buffer that must
    /// start zeroed needs no clearing pass after it. The calloc tiers do; the
    /// huge one gets its zeros from fresh kernel pages, which a `memset` would
    /// only fault in.
    pub fn zeroes_on_allocation(self) -> bool {
        match self {
            Self::LibcCalloc | Self::HugeCalloc => true,
            Self::StackAlloca
            | Self::LibcMalloc
            | Self::HugeAlloc
            | Self::ArenaBump
            | Self::SharedAlloc
            | Self::StdlibFfiHandle => false,
        }
    }
}

/// What the data region of a fresh `new T[n]` holds when the allocation returns.
///
/// Orthogonal to [`HirAllocStrategy`]: the strategy says *where* the buffer
/// lives, this says *what its slots contain*. The two meet in one place — the
/// huge tier is stamped [`HirAllocStrategy::HugeCalloc`] for a zeroed buffer and
/// [`HirAllocStrategy::HugeAlloc`] for an uninitialised one — and codegen clears
/// the buffer itself only when the stamped tier does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum DataInit {
    /// Every byte reads zero. A slot nobody wrote is a null, so the scope-exit
    /// walk over an owning-element buffer releases nothing for it, and a read
    /// sees `0`. The default: the direction that cannot expose garbage, at the
    /// price of a clearing pass that a proof may remove.
    #[default]
    Zeroed,
    /// The allocator's bytes stand. Sema proved every slot is written before it
    /// is read and before any teardown visits it, and that the element owns
    /// nothing a stale slot could release — see `uninit_alloc`.
    Uninitialised,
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

impl Default for ArrayCountCheck {
    /// Conservative default: emit the guard. `alloc_routing::run`
    /// downgrades to [`Self::None`] when the count is provably
    /// non-negative.
    fn default() -> Self {
        Self::RequireNonNegative
    }
}
