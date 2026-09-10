#![deny(unsafe_code)]
#![deny(unreachable_pub)]
//! Layer: L0 — Kernel — language-agnostic mechanism.
//! Depends on: axle_common (L1).
//!
//! LLVM IR construction kernel — the HIR-agnostic **mechanism** `axle_codegen`
//! builds its lowerers on. It owns the LLVM plumbing a back end would
//! otherwise repeat, and it names no Axle type: deciding *what* to emit stays
//! with the caller that reads the HIR, and this crate assembles what it is
//! told to (R-09).
//!
//! # The surface
//!
//! Every name below is exported here, and only here — the modules are private,
//! so this list is the whole of what the crate delivers rather than most of
//! it. `deny(unreachable_pub)` is what keeps that a fact: an item left `pub`
//! in a private module is published by nobody and reachable by nobody, and it
//! reads to the next author as a door somebody meant to open. Read the list in
//! ten groups:
//!
//! 1. **The carrier, and what it answers with**
//! 2. **Control flow, as regions rather than blocks**
//! 3. **Calls, and the signatures they imply**
//! 4. **Reading a value, or a type, back**
//! 5. **The LLVM types a back end names**
//! 6. **How an operation is spelled**
//! 7. **Annotating what was emitted**
//! 8. **Defining and folding at module level**
//! 9. **Target, optimisation, emission**
//! 10. **Bookkeeping a back end rides on**
//!
//! ## 1. The carrier, and what it answers with
//!
//! The one type a lowerer holds: `FnBuilder` over the LLVM context and builder.
//! Everything it hands back is a value that carries what a caller would otherwise
//! have to remember — a `Block` it can only emit into, an `Addr` that knows its
//! pointee, a `Cond` that is an `i1`, a `PhiSeal` that must be closed.
//!
//! ## 2. Control flow, as regions rather than blocks
//!
//! Each is a shape a back end would otherwise assemble from `append` and
//! `cond_br`: open it, fill the arms, close it. All are `#[must_use]`, so a region
//! left open is a compile error and not a block without a terminator.
//!
//! ## 3. Calls, and the signatures they imply
//!
//! `CallArgs` holds a call's operands and derives the parameter types from
//! them, so the two cannot be stated apart; `FnParams` is the same builder where
//! there are no values yet.
//!
//! ## 4. Reading a value, or a type, back
//!
//! The `IrResult` alternative to inkwell's panicking `into_*_value()`: the
//! caller states the operand-kind invariant it holds, and a mismatch surfaces as a
//! named refusal instead of a panic.
//!
//! ## 5. The LLVM types a back end names
//!
//! A width comes from an `IntKind`, not from a spelling; the pointer type is
//! opaque and has one answer.
//!
//! ## 6. How an operation is spelled
//!
//! The facts that pick one instruction over another, each named for what it
//! means in the language rather than for LLVM's token.
//!
//! ## 7. Annotating what was emitted
//!
//! Metadata and attributes: what the IR already says, plus what the back end
//! knows and LLVM cannot re-derive. An attribute set is a comparable plan, so the
//! derivation is testable by equality rather than by searching printed IR.
//!
//! ## 8. Defining and folding at module level
//!
//! Globals, intrinsic declarations, and merging another module in — each
//! keyed by symbol name, which is what makes a second request idempotent instead
//! of a second definition.
//!
//! ## 9. Target, optimisation, emission
//!
//! From a module to a file: which machine, which passes, which format — and
//! the linker, driven in this process so it cannot be a version other than the one
//! the compiler was built against.
//!
//! ## 10. Bookkeeping a back end rides on
//!
//! Not IR: the stores and oracles that would otherwise be re-invented per
//! back end, each with an invariant worth holding in one place.

mod alloc;
mod attr_plan;
mod attributes;
mod builder;
mod builtins;
mod cond_branch;
mod counted_loop;
mod dense_map;
mod diamond;
mod emit;
mod fast_path;
mod globals;
mod identity;
mod intrinsics;
mod layout;
mod link;
mod lld;
mod metadata;
mod native_ir;
mod passes;
mod redirect;
mod scoped_cache;
mod strength_reduce;
mod synth_fn;
mod tag_switch;
mod target;
mod units;

#[cfg(test)]
mod tests;

// ── 1. The carrier, and what it answers with ───────────────────────────────────
pub use builder::{Addr, Block, Cond, ElemGep, FnBuilder, IrError, IrResult, PhiSeal};

// ── 2. Control flow, as regions rather than blocks ─────────────────────────────
pub use builder::{
    GuardAbort, GuardLabels, GuardSplit, InBounds, IndexProof, IntWindow, SplitLabels, WindowGuard,
    WindowGuardLabels,
};
pub use cond_branch::{
    CondBranch, CondBranchElse, CondBranchLabels, CondGuard, CondGuardLabels, GuardedEdge,
    NullGuard, NullGuardLabels,
};
pub use counted_loop::{CountedLoop, CountedLoopLabels};
pub use diamond::{BranchOutcome, Diamond};
pub use fast_path::{FastPath, FastPathFallback, FastPathLabels};
pub use synth_fn::{SynthFn, SynthFnPlan};
pub use tag_switch::{TagSwitch, TagSwitchLabels};

// ── 3. Calls, and the signatures they imply ────────────────────────────────────
pub use alloc::{emit_checked_alloc, AllocLabels, AllocRequest, NullAbort};
pub use builder::{
    abi_fn_type, call_site_basic, code_fn_type, nth_param, ArgMismatch, CallArgs, CallShape,
    FnParams, ShapedReturn,
};

// ── 4. Reading a value, or a type, back ────────────────────────────────────────
pub use builder::{
    expect_aggregate_struct, expect_array_type, expect_float, expect_float_type, expect_int,
    expect_int_type, expect_ptr, expect_ptr_type, expect_struct, expect_struct_type, expect_vector,
    expect_vector_type, instruction_of, operand_value, tag_first_constant,
};

// ── 5. The LLVM types a back end names ─────────────────────────────────────────
pub use builder::{array_type_of, fat_pointer_type, int_type_of, opaque_ptr_type};

// ── 6. How an operation is spelled ─────────────────────────────────────────────
pub use builder::{
    stamp_fast_math, stamp_fast_math_on_value, Abi64Encoding, FastMath, FloatCmp, IntCmp,
    IntWrapFlags, OrderRel, PrefetchCache, PrefetchLocality, PrefetchRw, PrefetchSpec, Signedness,
    SyncScope,
};

// ── 7. Annotating what was emitted ─────────────────────────────────────────────
pub use attr_plan::{
    allocator_plan, apply_allocator_attrs, apply_fn_plan, AllocSizePlan, FnAttrPlan, ParamAttrPlan,
    ReturnAttrPlan,
};
pub use attributes::{
    apply_call_param_align, apply_call_param_attr, apply_fn_allocsize, apply_fn_attr,
    apply_fn_memory_effect, apply_fn_string, apply_param_align, apply_param_attr,
    apply_param_dereferenceable, apply_return_attr, apply_return_dereferenceable, set_call_conv,
    set_call_site_conv, Access, AttrKind, MemoryEffectSpec,
};
pub use metadata::{MdBuilder, MdNode, MdOperand};

// ── 8. Defining and folding at module level ────────────────────────────────────
pub use globals::{define_content_addressed, get_or_define_tls_global, GlobalScope};
pub use intrinsics::{get_or_create_global, get_or_declare_fn};
pub use link::{
    import_bitcode_as_available_externally, link_bitcode_module, ModuleLinkError,
    LL_ATTR_TARGET_CPU, LL_ATTR_TARGET_FEATURES,
};
pub use native_ir::{NativeIrFoldError, NativeIrLeaf, NativeIrRegistry};
pub use redirect::{redirect_allocators, RedirectOutcome, ALLOC_STATS_REDIRECTS};

// ── 9. Target, optimisation, emission ──────────────────────────────────────────
pub use emit::{verify_and_write, BackendError, EmitFormat, EmitTimings};
pub use lld::{link as lld_link, Flavor as LldFlavor, LldError};
pub use passes::{run_pipeline, MergeFunctions, PassPipeline};
pub use target::{
    build_machine, build_machine_for_key, MachineCache, MachineKey, Reloc, TargetMachineError,
    DEFAULT_CODE_MODEL, DEFAULT_RELOC,
};
pub use units::{emit_units, UnitEmitError};

// ── 10. Bookkeeping a back end rides on ─────────────────────────────────────────
pub use builtins::{Arity, BuiltinDispatcher, LowerFn};
pub use dense_map::DenseMap;
pub use identity::{LlvmTypeId, LlvmTypeIdentity, SsaId, SsaIdentity};
pub use layout::AbiLayout;
pub use scoped_cache::{BlockScoped, CacheScope, Clearable, FnScoped, ScopedCache, ScopedCacheSet};
pub use strength_reduce::signed_magic_64;
