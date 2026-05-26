//! Shared numeric / structural limits used across compiler phases.
//!
//! Lives in L1 so sema and codegen can pin the same arbitrary bounds
//! (e.g. inheritance-chain depth) without duplicating literals.

/// Depth limit for walking a class `base` chain before bailing on a
/// cyclic or malformed HIR. 64 is arbitrary-but-generous: no real
/// inheritance chain reaches it, and a poisoned HIR can't spin
/// forever.
///
/// Honoured by sema (`assignability::is_subclass_of`,
/// `checks::exception_check`) and by codegen (`expr::rtti` walk).
pub const MAX_INHERITANCE_DEPTH: usize = 64;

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

/// Maximum top-level statement count in a function body for sema to
/// stamp `InlineHint::Hint` (soft inline suggestion). Above the
/// threshold the inline decision falls back to `InlineHint::None`
/// and LLVM's cost model takes over.
pub const INLINE_HINT_STMT_THRESHOLD: usize = 5;

/// Maximum count `N` for sema to stack-promote a `T[N]` literal in
/// `expr::mem::collections`. Pairs with
/// [`STACK_ARRAY_BYTES_THRESHOLD`] : both gates must hold. Bounds the
/// at-sema-time clone overhead under a synthesised stack initialiser.
pub const STACK_ARRAY_MAX_COUNT: u64 = 64;

/// Byte budget for a stack-promoted `T[N]` literal. Pairs with
/// [`STACK_ARRAY_MAX_COUNT`]. Keeps the synthesised stack frame
/// growth predictable across nested calls.
pub const STACK_ARRAY_BYTES_THRESHOLD: u64 = 512;
