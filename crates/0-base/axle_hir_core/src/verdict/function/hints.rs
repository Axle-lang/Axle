//! The per-function contracts a source annotation or a sema pass states:
//! floating-point precision, inlining, heat and whether a call may park.
//!
//! Every enum defaults to the "nothing declared" word, which is the value a
//! function built before the stamping pass reads.

use std::collections::HashSet;

use crate::ids::FunctionId;
use crate::stamp::Reason;

/// Floating-point precision contract for a function; maps to LLVM's fast-math
/// flag bundle. `Contract` permits fused multiply-add and none of the
/// reassociation, NaN, infinity or signed-zero relaxations that change
/// observable arithmetic.
///
/// The source picks one with `@float(fast)`, `@float(strict)` or
/// `@float(contract)` — the words are [`super::AnnotationValue`]'s.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FpMode {
    /// All relaxations off. Safe for hash and crypto code.
    Strict,
    /// `contract` only — `fma` fusion and nothing else. The default.
    #[default]
    Contract,
    /// Every relaxation (`nnan`/`ninf`/`nsz`/`arcp`/`contract`/`afn`/`reassoc`),
    /// for code indifferent to NaNs, signed zeros and reassociation.
    Fast,
}

/// Whether calling a function may park the calling task: its frame, or one it
/// calls on the same stack, waits on something another task or the kernel
/// releases — a channel, a lock, a latch, a blocking call handed to a worker.
///
/// `Returns` is the default for the reason that it is only a claim about the
/// body the compilation cannot see: a body it *can* see is read for its own
/// waits, and a native that says nothing is taken at its word.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Wait {
    /// Calling it never parks the caller.
    #[default]
    Returns,
    /// `@wait(parks)`: calling it may park the caller's task — or drive the
    /// thread's loop in place, when the caller is not a task.
    Parks,
}

/// How often a function's source declares it runs, written `@heat(…)` — the
/// words are [`super::AnnotationValue`]'s.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Heat {
    /// Nothing declared: the analyses and LLVM judge.
    #[default]
    Unmarked,
    /// `@heat(cold)`: rarely run. Kept out of line, its call sites laid out as
    /// unlikely — the path that stuffs a byte, reports an error, grows a
    /// buffer.
    Cold,
}

/// What a function is asked of inlining: by its source, written `@inline(…)`
/// with the words of [`super::AnnotationValue`], or by the compiler for a copy
/// it made itself ([`InlineRequest::Demanded`]).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum InlineRequest {
    /// Nothing asked: `inline_decision` judges by size.
    #[default]
    Unmarked,
    /// `@inline(always)`: folded into every caller, wherever folding is legal.
    Always,
    /// `@inline(never)`: kept out of line.
    Never,
    /// The compiler asked for what `@inline(always)` asks, for a copy it made
    /// itself: folded into every caller wherever folding is legal, journalled
    /// as the compiler's request and not the source's.
    Demanded,
}

impl InlineRequest {
    /// Whether the body is to be folded into every caller wherever folding is
    /// legal, asked by the source or by the compiler.
    pub fn folds_into_every_caller(self) -> bool {
        match self {
            InlineRequest::Always | InlineRequest::Demanded => true,
            InlineRequest::Unmarked | InlineRequest::Never => false,
        }
    }

    /// The rule that records a demanded fold granted, naming who asked for it;
    /// `None` when nothing demanded one.
    pub fn folded_reason(self) -> Option<Reason> {
        match self {
            InlineRequest::Always => Some(Reason::AuthoredInlineAlways),
            InlineRequest::Demanded => Some(Reason::DemandedInlineAlways),
            InlineRequest::Unmarked | InlineRequest::Never => None,
        }
    }

    /// The rule that records a demanded fold a gate refused, naming who asked
    /// for it; `None` when nothing demanded one.
    pub fn refused_reason(self) -> Option<Reason> {
        match self {
            InlineRequest::Always => Some(Reason::AuthoredInlineAlwaysFoldRefused),
            InlineRequest::Demanded => Some(Reason::DemandedInlineFoldRefused),
            InlineRequest::Unmarked | InlineRequest::Never => None,
        }
    }
}

/// Compiler hint to the LLVM inliner — set by sema, read by codegen.
///
/// Sema's offer, not the verdict: codegen forces `alwaysinline` only at `-O0`,
/// where no pass runs, and for a requested fold (`@inline(always)` or
/// `InlineRequest::Demanded`); from `-O1` a size-derived `Always` is an
/// `inlinehint` the cost model weighs.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum InlineHint {
    /// No hint — let LLVM's cost model decide. Also the tier of a native or
    /// machine, which has no Axle-side body to fold.
    #[default]
    None,
    /// `inlinehint` — soft suggestion. Sema picks this when the body, counted
    /// after its `Always` callees have landed in it, has at most
    /// `axle_common::limits::INLINE_HINT_STMT_THRESHOLD` statements and does not
    /// earn `Always`; also for a small body the `Always` gates refuse (a call
    /// cycle, an arena body, the growth budget) and an `@inline(always)` one
    /// they refuse.
    Hint,
    /// `alwaysinline` — the body is folded into every caller wherever folding is
    /// legal: `@inline(always)`, a demanded fold (`InlineRequest::Demanded`), or
    /// a body of at most
    /// `axle_common::limits::INLINE_ALWAYS_STMT_THRESHOLD` statements (counted
    /// at every nesting depth) within the growth budget
    /// (`inline_decision::folds_into_caller`). Never granted to a call-cycle
    /// member (LLVM rejects `alwaysinline` there) or an arena body (folding
    /// merges the two arena scopes).
    Always,
    /// `noinline` — rarely-run code kept off the hot path: a body moved out of
    /// a caller so the caller folds small (`HirFunction::split_from`), or one
    /// declared `@heat(cold)` or `@inline(never)`. Folding it back undoes the
    /// move or the declaration.
    Never,
}

/// Whether a function's signature may carry the failure transport: a trailing
/// failure record its caller owns, and a return of `{ i64 tag, T }`.
///
/// Decided by `hir_analyses::failure_record` from what the HIR says about the
/// function. The build's linkage (a relocatable blob owns bodies a linker
/// declares elsewhere) is not a fact about the program and is asked beside this
/// verdict by codegen, which declares the signature and every call site from the
/// two together, so a disagreement cannot arise.
///
/// Defaults to [`Self::Barred`]: a function the pass never reached keeps the
/// plain signature on both sides of every call.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FailureRecord {
    /// The signature stays plain: the function either throws nothing or has a
    /// caller that holds no record to hand over.
    #[default]
    Barred,
    /// A function that can raise, whose every caller is a direct call the
    /// program emits.
    Admitted,
}

/// The calling convention a function's definition and every direct call to it
/// carry.
///
/// Decided by `hir_analyses::abi::call_convention` from what the HIR says about the
/// function: the private convention is sound only when every caller is a direct
/// call this program emits. The build's linkage is asked beside this verdict by
/// codegen, as it is for [`FailureRecord`], so the declaration and every call
/// site read one pair.
///
/// Defaults to [`Self::C`]: a function the pass never reached keeps the
/// convention every caller, inside the program or out, agrees on.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CallConvention {
    /// The platform's C convention.
    #[default]
    C,
    /// LLVM's `fastcc`: a free function only direct calls of this program
    /// reach.
    Fast,
}

/// Whether a function's address is taken anywhere in the program (a dispatch
/// row, a spawn target, a first-class value), which lets a caller outside the
/// direct-call edges reach it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FunctionAddress {
    /// Something holds the function's address.
    Taken,
    /// Only direct calls name the function.
    NotTaken,
}

impl FunctionAddress {
    /// The address state of `function` among `taken`, the program's
    /// address-taken set.
    pub fn of(function: FunctionId, taken: &HashSet<FunctionId>) -> Self {
        match taken.contains(&function) {
            true => FunctionAddress::Taken,
            false => FunctionAddress::NotTaken,
        }
    }
}

#[cfg(test)]
#[path = "hints_tests.rs"]
mod hints_tests;
