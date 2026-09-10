//! Layer: L0 — Kernel — language-agnostic mechanism.
//! Depends on: axle_common (L1).
//!
//! LLVM IR construction kernel — Layer 0 (L0 KERNEL).
//!
//! The low-level, HIR-agnostic **mechanism** on which `axle_codegen`
//! builds its lowerers. It owns the raw LLVM plumbing a back-end
//! repeats — appending basic blocks, branching, sealing φ-nodes,
//! loading / storing — behind a small carrier ([`FnBuilder`]) that holds
//! the `Context` + `Builder` and exposes chained, intention-named
//! operations. It references neither the HIR nor any Axle type: the
//! decision *what* to emit stays in `axle_codegen` (which reads the
//! HIR); this crate only *assembles* the IR it is told to.
//!
//! Modules:
//! - [`builtins`] — [`builtins::BuiltinDispatcher`], the generic id →
//!   (arity, lowering) router a back-end registers its builtins on, so
//!   the parallel arity/dispatch string-compare chains collapse to one
//!   declarative registration.
//! - [`builder`] — [`FnBuilder`], the IR-assembly carrier, the typed
//!   `expect_*` downcasts (the `IrResult` alternative to inkwell's
//!   panicking `into_*_value()`), plus [`IrError`] (mapped back to
//!   `CodegenError` by one `From` on the codegen side).
//! - [`diamond`] — [`diamond::Diamond`], the 2-way control-flow diamond
//!   φ-seal, decoupled from `ProgramCodegen`. It assembles the φ and nothing
//!   else; the regions that append the blocks and emit the branch are below.
//! - [`cond_branch`] — the regions above that seal, one per arm count:
//!   [`cond_branch::CondBranch`] (two arms, a φ or nothing — two types, so a
//!   region whose first arm was never sealed has no value to close),
//!   [`cond_branch::CondGuard`] (one arm, no empty `else` block to pay for),
//!   and [`cond_branch::NullGuard`] (that guard with its condition and its
//!   edge chosen). All three take each arm's φ predecessor from the builder
//!   rather than from the caller — an arm that opened control flow of its own
//!   ends somewhere other than where it started, and naming its entry block in
//!   the φ is the mistake a hand-rolled copy makes because the entry is the
//!   block it has a variable for.
//! - [`layout`] — [`layout::AbiLayout`], the datalayout-driven ABI
//!   size / alignment oracle a back-end queries for concrete `align N`
//!   / `dereferenceable(N)` operands.
//! - [`dense_map`] — [`dense_map::DenseMap`], the monotone-`u32`-keyed
//!   id → slot store the back-end's per-function binding state rides
//!   instead of a `HashMap` (direct indexing for ids minted in order).
//! - [`scoped_cache`] — [`scoped_cache::ScopedCacheSet`], the registry that
//!   invalidates a group of value caches by their declared scope, so a
//!   back-end never re-enumerates its caches by hand at each block change
//!   (a cache missing from such a list is a silent stale-value miscompile).
//! - [`attr_plan`] — [`attr_plan::FnAttrPlan`], one function's LLVM
//!   attribute set as comparable data, derived by the back-end and applied
//!   by [`attr_plan::apply_fn_plan`], so the derivation is testable by plan
//!   equality instead of by searching printed IR.
//! - [`globals`] — module-global definition
//!   ([`globals::get_or_define_tls_global`]), the linkage / storage-class
//!   plumbing a back-end would otherwise open-code against inkwell.
//! - [`link`] — module folding ([`link::import_ir_as_available_externally`],
//!   [`link::link_bitcode_module`]): parse a buffer into a fresh module and
//!   `link_in_module` it, with the import path re-tagging definitions
//!   `available_externally` so the optimiser inlines them.
//! - [`lld`] — linker invocation ([`lld::link`]): LLD driven **in this
//!   process** rather than spawned, so the linker ships with the compiler and
//!   cannot be a version other than the one it was built against.
//! - [`native_ir`] — [`native_ir::NativeIrRegistry`], the named-leaf
//!   bookkeeping wrapped around `link`'s import path: a back-end registers
//!   [`native_ir::NativeIrLeaf`]s (a name + a textual-IR blob, possibly
//!   empty) and folds every registered leaf into a module with one
//!   [`native_ir::NativeIrRegistry::fold_into`] call instead of hand-rolling
//!   the loop + naming scheme itself.
//! - [`strength_reduce`] — pure integer-division magic-multiply constants
//!   ([`strength_reduce::signed_magic_64`]); the number theory a back-end
//!   substitutes for a hardware `idiv`, IR-free.
//! - [`target`] — [`target::build_machine`], the single `TargetMachine`
//!   constructor (relocation / code-model defaults live here), so the
//!   back-end never hand-rolls `create_target_machine` per emit site,
//!   plus [`target::MachineCache`], the per-owner memo that amortises the
//!   (non-free) LLVM subtarget scrape across same-config builds.

// `deny` rather than `forbid` so four audited modules can carry an
// `#[allow(unsafe_code)]`, each for an operation LLVM offers no safe path to:
// `builder/gep.rs` (inkwell marks `build_gep` / `build_in_bounds_gep`
// `unsafe` — the in-bounds proof is the caller's and no wrapper can discharge
// it), `builder/flags.rs` (no constructor builds an `add` carrying both `nsw`
// and `nuw`; the flag bits are set through `llvm-sys`),
// `metadata/distinct.rs` (a self-referential node needs an operand rewritten
// in place), and `lld.rs` (LLD's entry point is C++: `llvm::ArrayRef` and
// `llvm::raw_ostream` do not cross an `extern "C"` boundary, so the call goes
// through a shim, and reaching the shim is `unsafe`). In each case the choice
// is where the `unsafe` lives: in one audited module here, or re-derived at
// every back-end call site that needs the operation. Centralising it is what
// `unsafe` encapsulation is for, and it lets the guarded surface stay whole
// with no exception carved out of it. No fifth module may repeat the `allow`.
#![deny(unsafe_code)]

pub mod alloc;
pub mod attr_plan;
pub mod attributes;
pub mod builder;
pub mod builtins;
pub mod cond_branch;
pub mod counted_loop;
pub mod dense_map;
pub mod diamond;
pub mod emit;
pub mod fast_path;
pub mod globals;
pub mod identity;
pub mod intrinsics;
pub mod layout;
pub mod link;
pub mod lld;
pub mod metadata;
pub mod native_ir;
pub mod passes;
pub mod redirect;
pub mod scoped_cache;
pub mod strength_reduce;
pub mod synth_fn;
pub mod tag_switch;
pub mod target;
pub mod units;

#[cfg(test)]
mod tests;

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
pub use builder::{
    abi_fn_type, array_type_of, call_site_basic, code_fn_type, expect_aggregate_struct,
    expect_array_type, expect_float, expect_float_type, expect_int, expect_int_type, expect_ptr,
    expect_ptr_type, expect_struct, expect_struct_type, expect_vector, expect_vector_type,
    fat_pointer_type, instruction_of, nth_param, opaque_ptr_type, operand_value, shaped_fn_type,
    stamp_fast_math, stamp_fast_math_on_value, tag_first_constant, Abi64Encoding, Addr,
    ArgMismatch, Block, CallArgs, CallShape, Cond, ElemGep, FastMath, FloatCmp, FnBuilder,
    FnParams, GuardAbort, GuardLabels, GuardSplit, InBounds, IndexProof, IntCmp, IntWindow,
    IntWrapFlags, IrError, IrResult, OrderRel, PhiSeal, PrefetchCache, PrefetchLocality,
    PrefetchRw, PrefetchSpec, ShapedReturn, Signedness, SplitLabels, SyncScope, WindowGuard,
    WindowGuardLabels,
};
pub use builtins::{Arity, BuiltinDispatcher};
pub use cond_branch::{
    CondBranch, CondBranchElse, CondBranchLabels, CondGuard, CondGuardLabels, GuardedEdge,
    NullGuard, NullGuardLabels,
};
pub use counted_loop::{CountedLoop, CountedLoopLabels};
pub use dense_map::DenseMap;
pub use diamond::Diamond;
pub use emit::{verify_and_write, BackendError, EmitFormat, EmitTimings};
pub use fast_path::{FastPath, FastPathFallback, FastPathLabels};
pub use globals::{define_content_addressed, get_or_define_tls_global, GlobalScope};
pub use identity::{LlvmTypeId, LlvmTypeIdentity, SsaId, SsaIdentity};
pub use intrinsics::{get_or_create_global, get_or_declare_fn};
pub use layout::AbiLayout;
pub use link::{
    import_bitcode_as_available_externally, import_ir_as_available_externally,
    import_ir_as_linkonce_odr, link_bitcode_module, ModuleLinkError, LL_ATTR_TARGET_CPU,
    LL_ATTR_TARGET_FEATURES,
};
pub use metadata::{
    branch_weights_node, kind_id, md_node, md_string, set_metadata, MdBuilder, MdNode, MdOperand,
};
pub use native_ir::{NativeIrFoldError, NativeIrLeaf, NativeIrRegistry};
pub use passes::{run_pipeline, MergeFunctions, PassPipeline};
pub use scoped_cache::{BlockScoped, CacheScope, Clearable, FnScoped, ScopedCache, ScopedCacheSet};
pub use strength_reduce::signed_magic_64;
pub use synth_fn::{SynthFn, SynthFnPlan};
pub use tag_switch::{TagSwitch, TagSwitchLabels};
pub use target::{
    build_machine, build_machine_for_key, MachineCache, MachineKey, Reloc, TargetMachineError,
    DEFAULT_CODE_MODEL, DEFAULT_RELOC,
};
pub use units::{emit_units, UnitEmitError};
